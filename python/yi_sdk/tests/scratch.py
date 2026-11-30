"""A hermetic place for a real-binary test: a home and a small git repository of its own under the
worktree's target/, never the real home and never /tmp (Yi's checkpointer adds the working
directory to git). The repository has its own .git, so no lane can reach the shared one."""
import os, pathlib, shutil, signal, subprocess, unittest

ROOT = pathlib.Path(__file__).resolve().parents[3]
BASE = ROOT / "target" / "yi-sdk-tests"
BIN = os.environ.get("YI_BIN") or str(ROOT / "target" / "debug" / "yi")
CONFIG = '{"kernel": {"prewarm": false}, "model": "faux/faux-1", "lanes": {"enabled": false}}'
# One kernel venv for every test that boots a kernel, as the Rust journeys share theirs.
os.environ.setdefault("YI_KERNEL_VENV", str(ROOT / "target" / "tmp" / "drive-kernel-venv"))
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
        if not pathlib.Path(BIN).exists():
            self.fail(f"no yi binary at {BIN}: build it with `cargo build -p yi-cli` or set YI_BIN")
        import yi_sdk
        self.where = place(self.id().rsplit(".", 1)[-1])
        self.repo, self.home = self.where / "repo", self.where / "home"
        self.yi = yi_sdk.Yi(home=self.home, bin=BIN)
        self.saved = {k: os.environ.pop(k) for k in KEYS if k in os.environ}
        self.cwd = os.getcwd()
        os.chdir(self.repo)
        signal.signal(signal.SIGALRM, self.timeout)
        signal.alarm(120)

    def timeout(self, *_):
        raise TimeoutError("the test ran past 120 s")

    def tearDown(self):
        signal.alarm(0)
        os.chdir(self.cwd)
        os.environ.update(self.saved)
        left = children()
        for pid in left:
            os.kill(int(pid), signal.SIGKILL)
        shutil.rmtree(self.where, ignore_errors=True)
        self.assertEqual(left, [], "a yi acp child outlived its test")
