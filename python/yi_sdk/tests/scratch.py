"""A hermetic place for a real-binary test: a home and a small git repository of its own under the
worktree's target/, never the real home and never /tmp (Yi's checkpointer adds the working
directory to git). The repository has its own .git, so no lane can reach the shared one."""
import json, os, pathlib, pwd, shutil, signal, socket, subprocess, sys, time, unittest, zlib

import gateway

ROOT = pathlib.Path(__file__).resolve().parents[3]
BASE = ROOT / "target" / "yi-sdk-tests"
BIN = os.environ.get("YI_BIN") or str(ROOT / "target" / "debug" / "yi")
CONFIG = '{"kernel": {"prewarm": false}, "model": "faux/faux-1", "lanes": {"enabled": false}}'
# One kernel venv for every test that boots a kernel, as the Rust journeys share theirs.
os.environ.setdefault("YI_KERNEL_VENV", str(ROOT / "target" / "tmp" / "drive-kernel-venv"))
# A test's session is never refused by this machine's live load; admission has its own tests.
os.environ.setdefault("YI_HOST_SAMPLE", "cpus=8 load=200")
# Invariant: read once at import, before any test moves HOME, so the guard knows the outer home.
OUTER_HOME = os.environ.get("HOME", "")
# Waits for the test process, its parent, to end, then kills the process group its stdin names.
WATCH = """import os, signal, sys, time
test, group = os.getppid(), int(sys.stdin.read())
while os.getppid() == test:
    time.sleep(1)
os.killpg(group, signal.SIGKILL)
"""
KEYS = ("ANTHROPIC_API_KEY", "OPENAI_API_KEY", "OPENROUTER_API_KEY", "EXA_API_KEY", "GEMINI_API_KEY",
        "MOONSHOT_API_KEY", "KIMI_API_KEY", "DEEPSEEK_API_KEY", "XAI_API_KEY", "GROQ_API_KEY")


def place(name):
    where = BASE / f"{name}-{os.getpid()}"
    shutil.rmtree(where, ignore_errors=True)
    (where / "home" / ".yi").mkdir(parents=True)
    (where / "home" / ".yi" / "config.json").write_text(CONFIG)
    repo = where / "repo"
    repo.mkdir()
    (repo / "README.md").write_text("A scratch repository for one yi-sdk test.\n")
    git = ["git", "-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "-C", str(repo)]
    for step in (["init", "-q"], ["add", "."], ["commit", "-qm", "base"]):
        subprocess.run([*git, *step], check=True)
    return where


def children():
    """Child processes of this test process still alive: a leaked `yi acp` shows here."""
    out = subprocess.run(["pgrep", "-P", str(os.getpid())], capture_output=True, text=True).stdout.split()
    return [pid for pid in out if "yi" in cmdline(pid) and "acp" in cmdline(pid)]


def cmdline(pid):
    return subprocess.run(["ps", "-o", "command=", "-p", pid], capture_output=True, text=True).stdout


class Live(unittest.TestCase):
    """Each test gets `self.yi` (a hermetic client), `self.repo` as the working directory, a
    60 s alarm, and a check that no `yi acp` child outlived it."""

    def setUp(self):
        # Incident: a test started by hand with the real HOME reached the owner's live daemon.
        real = pwd.getpwuid(os.getuid()).pw_dir
        if not OUTER_HOME or os.path.realpath(OUTER_HOME) == os.path.realpath(real):
            self.fail(f"refusing to run with the real HOME {real}: set HOME to a fresh directory under "
                      f"{ROOT / 'target'} first, as crates/cli/tests/python_sdk.rs does")
        if not pathlib.Path(BIN).exists():
            self.fail(f"no yi binary at {BIN}: build it with `cargo build -p yi-cli` or set YI_BIN")
        import yi_sdk
        self.where = place(self.slot())
        self.addCleanup(shutil.rmtree, self.where, ignore_errors=True)
        self.repo, self.home = self.where / "repo", self.where / "home"
        outer = os.environ.get("HOME")
        os.environ["HOME"] = str(self.home)
        self.addCleanup(lambda: os.environ.__setitem__("HOME", outer) if outer else os.environ.pop("HOME", None))
        self.yi = yi_sdk.Yi(home=self.home, bin=BIN)
        self.saved = {k: os.environ.pop(k) for k in KEYS if k in os.environ}
        self.cwd = os.getcwd()
        os.chdir(self.repo)
        signal.signal(signal.SIGALRM, self.timeout)
        signal.alarm(120)

    def slot(self):
        return self.id().rsplit(".", 1)[-1]

    def timeout(self, *_):
        raise TimeoutError("the test ran past 120 s")

    def tearDown(self):
        signal.alarm(0)
        os.chdir(self.cwd)
        os.environ.update(self.saved)
        left = children()
        for pid in left:
            os.kill(int(pid), signal.SIGKILL)
        self.assertEqual(left, [], "a yi acp child outlived its test")


def descendants(pid):
    out = subprocess.run(["pgrep", "-P", str(pid)], capture_output=True, text=True).stdout.split()
    return [d for child in map(int, out) for d in (child, *descendants(child))]


def left(where):
    """Processes still running whose command line names this test's directory."""
    out = subprocess.run(["pgrep", "-f", str(where)], capture_output=True, text=True).stdout.split()
    return [pid for pid in out if int(pid) != os.getpid()]


class Served(Live):
    """Live, plus a real `yi serve` on the default socket of the test's own home (HOME points
    there for the test), its workers' model the loopback gateway. The daemon and its workers are
    stopped after each test, and a process still naming the test's directory fails it."""

    def slot(self):
        # Invariant: a unix socket path is at most 103 bytes, so the home's name is short.
        return f"d{zlib.crc32(self.id().encode()):08x}"

    def setUp(self):
        super().setUp()
        server, providers = gateway.serve()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        config = {**json.loads(CONFIG), "model": "loop/m1", "providers": providers}
        (self.home / ".yi" / "config.json").write_text(json.dumps(config))
        self.socket = self.home / ".yi" / "daemon.sock"
        import yi_sdk
        outer = os.path.join(OUTER_HOME, ".yi")
        if yi_sdk.socket_path() != str(self.socket) or str(self.socket).startswith(outer + os.sep):
            self.fail(f"refusing to run: the default socket is {yi_sdk.socket_path()}, not this test's "
                      f"{self.socket}, or it lies under the outer home's {outer}")
        self.daemon = subprocess.Popen([self.yi.binary(), "serve", "--socket", str(self.socket), "--session-dir",
                                        str(self.where / "sessions")], env=dict(os.environ),
                                       stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                                       stderr=subprocess.DEVNULL, start_new_session=True)
        # Incident: nextest's slow-timeout killed a run before any cleanup, and this daemon, in its
        # own session, ran on for hours with its worker; the watchdog outlives this process to end it.
        watchdog = subprocess.Popen([sys.executable, "-c", WATCH], stdin=subprocess.PIPE, stdout=subprocess.DEVNULL,
                                    stderr=subprocess.DEVNULL, start_new_session=True, text=True)
        watchdog.stdin.write(str(self.daemon.pid))
        watchdog.stdin.close()
        self.addCleanup(watchdog.wait)
        self.addCleanup(watchdog.kill)
        self.addCleanup(self.stop)
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            with socket.socket(socket.AF_UNIX) as probe:
                if probe.connect_ex(str(self.socket)) == 0:
                    return
            time.sleep(0.02)
        self.fail(f"yi serve did not listen on {self.socket} within 10 s")

    def stop(self):
        tree = descendants(self.daemon.pid)
        with socket.socket(socket.AF_UNIX) as stop:
            if stop.connect_ex(str(self.socket)) == 0:
                stop.sendall(b'{"jsonrpc":"2.0","id":1,"method":"_yi/shutdown"}\n')
        try:
            self.daemon.wait(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(self.daemon.pid, signal.SIGKILL)
            self.daemon.wait()
        for pid in tree:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
        time.sleep(0.2)
        stray = left(self.where)
        for pid in stray:
            os.kill(int(pid), signal.SIGKILL)
        self.assertEqual([cmdline(pid) for pid in stray], [], "a worker outlived its daemon")
