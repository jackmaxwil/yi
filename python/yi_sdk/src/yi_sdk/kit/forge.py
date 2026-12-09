#!/usr/bin/env python3
"""The one place the bot scripts reach the forge.

Transport is `fgj`, because fgj already holds the login and trusts the estate's CA; python's urllib
does not. Every call names its timeout, and nothing here defaults to forever: an unbounded forge call
is what hung `cmd_rerun` before #2379. This module imports none of the bot scripts, which import it.
"""
import contextlib
import json
import subprocess
import sys

try:
    from . import tape
except ImportError:
    import tape

HOST = "git.example.invalid"


class Unanswered(Exception):
    """The forge, or a model, did not answer; the words are the caller's own."""


def fgj(command, *, timeout, **options):
    """Run one `fgj` command, bounded by `timeout` seconds; TimeoutExpired when it did not answer."""
    if timeout is None:
        raise TypeError(f"a forge call names its timeout: {' '.join(command[:3])}")
    return tape.taped("fgj", command, options.get("input"), lambda: subprocess.run(command, capture_output=True, text=True, check=False,
                                                                                   timeout=timeout, **options), options.get("env"))


def api(method, path, payload=None, *, timeout, run=None):
    """A missing resource is None, the way check_pr_metadata's transport expects; `run` stands in for `fgj` (a replay).

    fgj prints the response body on stdout whatever the status and `HTTP <code>` on
    stderr with exit 1 when it is not 2xx, so a 404 is read from stderr, not parsed."""
    command = ["fgj", "api", "--hostname", HOST, "-X", method, path.lstrip("/")]
    body = None
    if payload is not None:
        command += ["--input", "-"]
        body = json.dumps(payload)
    out = (run or fgj)(command, input=body, timeout=timeout)
    if out.returncode and "HTTP 404" in out.stderr:
        return None
    text = (out.stdout or out.stderr).strip()
    try:
        answer = json.loads(text)
    except json.JSONDecodeError:
        answer = {"message": text}
    # Invariant: a nonzero exit is a refusal whatever it printed, so it always carries a `message` the callers read as one.
    if out.returncode and not (isinstance(answer, dict) and answer.get("message")):
        return {"message": f"{out.stderr.strip() or text or 'no output'} (fgj exit {out.returncode})"}
    return answer


def answered(transport, method, path, payload=None, *, timeout):
    """`transport`'s answer, or an error object when it did not answer in time, for a caller that already
    reads an error object as the forge's refusal."""
    try:
        return transport(method, path, payload, timeout=timeout)
    except subprocess.TimeoutExpired:
        return {"message": f"no answer within {timeout} s"}


def listed(answer, words, key=None):
    """`answer` as the list a listing returns (under `key` when it is wrapped in an object), else Unanswered
    in the caller's `words`: an error object or any other shape is a listing that failed, never an empty one."""
    if key is None:
        if isinstance(answer, list):
            return answer
        raise Unanswered(f"{words}: {answer.get('message') if isinstance(answer, dict) else answer}")
    rows = answer.get(key) if isinstance(answer, dict) else None
    if rows is None:
        raise Unanswered(f"{words}: {answer}")
    return rows


def paged(transport, url):
    """Every list endpoint here pages, and a miss on page 1 is silent, not an error. Incident: an
    endpoint that ignores `page` returns the same list forever, so a page with nothing new ends it."""
    page, seen = 1, set()
    while True:
        batch = transport("GET", f"{url}&limit=50&page={page}", None) or []
        fresh = [item for item in batch if json.dumps(item, sort_keys=True) not in seen]
        if not fresh:
            return
        seen |= {json.dumps(item, sort_keys=True) for item in fresh}
        yield from fresh
        page += 1


BOTS = ("forge_pr", "pr_review", "pr_autofix", "pr_queue", "bot_meter", "runner_retry", "owners", "bridge", "forge_tracking",
        "forgejo_pr_comment", "record_changes", "queue_program", "queue_shadow", "review_program", "fixer_program")


class Unconfirmed(str):
    """A write the forge did not confirm, in its words: falsy, so no caller reads it as done, and it says which."""

    def __bool__(self):
        return False


def wrote(transport, what, method, path, payload=None, *, timeout):
    """A write: the forge's answer once it confirmed it (True for an empty one), else Unconfirmed after one line saying `what`.
    A 404 (None) or an error object is refused; one that did not answer is unanswered, since it may or may not have landed."""
    try:
        answer = transport(method, path, payload, timeout=timeout)
    except subprocess.TimeoutExpired:
        answer = Unconfirmed(f"unanswered within {timeout} s")
    except OSError as err:
        answer = Unconfirmed(f"unanswered: fgj did not run: {err}")
    if answer is None or isinstance(answer, dict) and answer.get("message"):
        answer = Unconfirmed(f"refused: {'404' if answer is None else answer['message']}")
    if not isinstance(answer, Unconfirmed):
        return answer or True
    print(f"{what}: {answer}"[:300])
    return answer


def timeout_of(frame):
    """The `timeout` a transport frame was called with, as a parameter of its own or inside `*args`/`**kwargs`."""
    code, names, given = frame.f_code, frame.f_code.co_varnames, frame.f_locals
    at = code.co_argcount + code.co_kwonlyargcount
    if "timeout" in names[:at]:
        return given["timeout"]
    positional, keyword = [given[name] for name in names[:code.co_argcount]], {}
    if code.co_flags & 4:
        positional, at = positional + list(given[names[at]]), at + 1
    if code.co_flags & 8:
        keyword = given[names[at]]
    return positional[3] if len(positional) > 3 else keyword.get("timeout")


@contextlib.contextmanager
def watched():
    """Around a selfcheck: every call into the transport, `fgj`, or the stand-in a selfcheck put in place of
    `forge_pr.fgj_api` is recorded, and one that named no timeout fails the selfcheck at its end, by site. A call
    from selfcheck code itself, or under a check turned `off`, is a mutant's and is not judged."""
    import os, threading

    here, untimed = sys.modules[__name__], set()
    wrappers = {here.answered.__code__, here.wrote.__code__}

    def transports():
        codes = {here.api.__code__, here.fgj.__code__}
        for name in ("forge_pr", "__main__"):
            bound = getattr(sys.modules.get(name), "fgj_api", None)
            codes |= {bound.__code__} if hasattr(bound, "__code__") else set()
        return codes

    def hook(frame, event, arg):
        if event != "call" or frame.f_code not in transports():
            return
        try:
            caller = frame.f_back
            while caller.f_code in wrappers or caller.f_code is here.api.__code__:
                caller = caller.f_back
            up = caller
            while up:
                if up.f_code.co_name != "<module>" and up.f_locals.get("off"):
                    return
                up = up.f_back
            if "selfcheck" not in caller.f_code.co_qualname and timeout_of(frame) is None:
                untimed.add(f"{os.path.relpath(caller.f_code.co_filename)}:{caller.f_lineno} ({caller.f_code.co_qualname})")
        except Exception as err:
            untimed.add(f"{frame.f_code.co_filename}:{frame.f_lineno} (a call the recorder could not read: {err!r})")

    before = sys.getprofile(), threading.getprofile()
    sys.setprofile(hook)
    threading.setprofile(hook)
    try:
        yield untimed
    finally:
        sys.setprofile(before[0])
        threading.setprofile(before[1])
    for site in sorted(untimed):
        print(f"FAIL forge: {site} called the forge with no timeout")
    if untimed:
        raise SystemExit(1)


# Every `fgj` a fenced selfcheck tried that no case's stand-in served; a selfcheck with any here has a hole to the forge.
FENCED = []
# Incident: FIXER_STOPS=shadow, set on the forge, reached the fixer's commit hook, whose selfcheck then refused every fix
# for a day (2026-12-03). The switches a bot reads from its job; a selfcheck starts with none and sets what a case names.
# Each with the values the workflows document for it; None is a path or a clock the guardrail fills in (`switched`).
SWITCHES = {"FIXER_STOPS": ("shadow", "on"), "FIXER_TIER_SPLIT": ("on",), "FIXER_SHADOW": ("on",), "BOT_ASK": ("cli", "sdk"),
            "QUEUE_ROWS": ("shadow", "on"), "QUEUE_SHADOW": ("on",), "REVIEW_SHADOW": ("on",), "STATE_REPORT": ("on",),
            "MERGE_QUEUE": ("shadow", "on"), "RECORD_CHANGES": ("on",), "REVIEW_CAP": ("on",), "QUEUE_TAPE": None,
            "REVIEW_JOB_STARTED": None, "YI_ROUND_AUTHORS": ("yi-bot,jack",), "YI_REVIEW_MODEL": ("openrouter/anthropic/claude-haiku-5.5",),
            "YI_BIN": None, "CI": ("true",), "GITHUB_ACTIONS": ("true",), "REVIEW_THINKING": ("medium",),
            "REVIEW_FALLBACK_MODEL": ("openrouter/anthropic/claude-haiku-5.5",), "REVIEW_MAX_PARALLEL": ("2",)}
ROUNDS = 1 + max(len(values or ()) for values in SWITCHES.values())


def switched(n, out):
    """The NAME=value words of guardrail round `n`: every switch at its n-th documented value (its last once they run
    out), and in the final round each misspelled, so a selfcheck that reads any value of any switch fails somewhere."""
    fill = {"QUEUE_TAPE": f"{out}/switched-{n}.tape", "REVIEW_JOB_STARTED": "1", "YI_BIN": f"{out}/switched-{n}-yi"}
    return [f"{name}={fill[name] if values is None else values[min(n, len(values) - 1)][::-1 if n == ROUNDS - 1 else 1]}"
            for name, values in SWITCHES.items()]


@contextlib.contextmanager
def sealed():
    """Around a whole selfcheck: every switch in SWITCHES out of the environment, put back however it ends."""
    import os

    saved = {name: os.environ.pop(name) for name in SWITCHES if name in os.environ}
    try:
        yield
    finally:
        os.environ.update(saved)


class Fenced(Exception):
    """An `fgj` call a selfcheck's own stand-in did not answer, refused before any process ran."""


@contextlib.contextmanager
def fenced():
    """Around a whole selfcheck: no `fgj` reaches a forge, whichever case forgot its stand-in. A call through
    `subprocess.run` is refused as Fenced, and a process that slips past finds a refusing `fgj` first on PATH; both
    land in FENCED. Invariant: two layers, so a mutant that removes one guard is still refused by the other."""
    import os, pathlib, tempfile
    from unittest import mock

    real = subprocess.run

    def run(command, *args, **options):
        if not isinstance(command, str) and command and str(command[0]) == "fgj":
            FENCED.append(" ".join(map(str, command[:8])))
            raise Fenced(f"a selfcheck reached for the forge with no stand-in: {' '.join(map(str, command[:8]))}")
        return real(command, *args, **options)
    with tempfile.TemporaryDirectory(prefix="yi-fence-") as tmp:
        shim, log = pathlib.Path(tmp, "fgj"), pathlib.Path(tmp, "reached")
        shim.write_text(f'#!/bin/sh\necho "fgj $*" >> {log}\necho "fenced: no forge in a selfcheck" >&2\nexit 1\n')
        shim.chmod(0o755)
        try:
            with mock.patch.object(subprocess, "run", run), mock.patch.dict(os.environ, {"PATH": f"{tmp}{os.pathsep}{os.environ.get('PATH', '')}"}):
                yield shim
        finally:
            FENCED.extend(log.read_text().splitlines() if log.exists() else [])


def untimed_caller(transport):
    """A production-shaped caller that names no timeout: the selfcheck's proof that the recorder sees one."""
    return transport("GET", "user")


# Selfcheck helpers named before the `*cases` convention; each calls a verb only to drive it under a stand-in forge.
SELFCHECK_CODE = ("checks", "check_retry_flow", "check_merge_flow", "rerun_worst")


def graph(here=None):
    """Bot script to the bot scripts it imports at module level or in a function a bot can run. Exempt are `main`, `build_parser`,
    selfcheck code (`*selfcheck*`, `*cases`, SELFCHECK_CODE) and a `cmd_*` verb only while no code a bot runs names it."""
    import ast, pathlib

    kit = pathlib.Path(__file__).resolve()
    here, names = pathlib.Path(here or (kit.parents[5] if len(kit.parents) > 5 else kit) / "scripts"), {*BOTS, "forge", "gitrun", "ledger"}
    if not here.is_dir():
        raise SystemExit(f"forge: no scripts/ in a Yi checkout above {kit.parent}")
    files = [*here.glob("*.py"), *here.glob("*/*.py"), *pathlib.Path(__file__).parent.glob("*.py")]
    tops = [(path.stem, top) for path in files if path.stem in names for top in ast.parse(path.read_text()).body]
    runs = lambda name: not (name in ("main", "build_parser", *SELFCHECK_CODE) or "selfcheck" in name or name.endswith("cases"))
    live, verbs = set(), {"pending"}
    while verbs:
        ran = [(stem, top) for stem, top in tops if runs(name := getattr(top, "name", "")) and (not name.startswith("cmd_") or name in live)]
        verbs = {n.attr if isinstance(n, ast.Attribute) else n.id for _, top in ran for n in ast.walk(top)
                 if isinstance(n, (ast.Attribute, ast.Name)) and (n.attr if isinstance(n, ast.Attribute) else n.id).startswith("cmd_")} - live
        live |= verbs
    found = {stem: set() for stem, _ in tops}
    for stem, top in ran:
        found[stem] |= {a.name for node in ast.walk(top) if isinstance(node, ast.Import) for a in node.names}
        found[stem] |= {node.module for node in ast.walk(top) if isinstance(node, ast.ImportFrom)}
    return {stem: imported & names for stem, imported in found.items()}


def cycle(edges):
    """One import cycle in `edges`, as the path that closes it, or None."""
    def walk(path):
        for nxt in sorted(edges.get(path[-1], ())):
            if nxt in path:
                return path[path.index(nxt):] + [nxt]
            if found := walk(path + [nxt]):
                return found
    return next((found for start in sorted(edges) if (found := walk([start]))), None)


def selfcheck():
    import io, itertools, pathlib, tempfile
    from unittest import mock

    bad, ran = [], []
    edges = graph()
    if edges["forge"]:
        bad.append(f"the forge module imports the bot scripts {sorted(edges['forge'])}, which import it")
    if found := cycle(edges):
        bad.append(f"the bot scripts import each other in a cycle a library call runs: {' -> '.join(found)}")
    with tempfile.TemporaryDirectory() as tmp:
        # A verb a tick calls (the queue's eject runs `forge_pr.cmd_update`) is library code; one only a person runs hands off.
        for stem, text in (("forge_pr", "def cmd_update():\n    import pr_queue\n"), ("pr_queue", "def tick():\n    import forge_pr\n    forge_pr.cmd_update()\n"),
                           ("owners", "def cmd_open():\n    import forge_pr\n"), ("bridge", "import owners\n")):
            pathlib.Path(tmp, f"{stem}.py").write_text(text)
        if cycle(graph(tmp)) != ["forge_pr", "pr_queue", "forge_pr"] or graph(tmp)["owners"]:
            bad.append(f"a lazy import a tick runs closing a cycle went unseen, or a person's verb was counted: {graph(tmp)}")
    with mock.patch.object(subprocess, "run", lambda *a, **k: ran.append(k.get("timeout")) or subprocess.CompletedProcess(a, 0, "[]", "")):
        for call in (lambda: api("GET", "user"), lambda: api("GET", "user", timeout=None), lambda: fgj(["fgj", "pr"], timeout=None)):
            try:
                call()
                bad.append("a forge call with no timeout ran")
            except TypeError:
                pass
        if api("GET", "user", timeout=7) != [] or ran != [7]:
            bad.append(f"a bounded call did not reach fgj with its timeout: {ran}")
    # A nonzero exit is never an answer: a silent one, or a 500 whose JSON carries no `message`, is the forge's refusal.
    for out, err in (("", ""), ('{"errors": ["x"]}', "HTTP 500")):
        with mock.patch.object(subprocess, "run", lambda *a, **k: subprocess.CompletedProcess(a, 1, out, err)), contextlib.redirect_stdout(io.StringIO()):
            got = api("DELETE", "x", timeout=7)
            moved = wrote(lambda *a, **k: got, "w", "DELETE", "x", timeout=7)
        if not (isinstance(got, dict) and got.get("message")) or moved:
            bad.append(f"an fgj exit 1 printing {out!r} {err!r} read as {got!r}")
    def missing(*a, **k):
        raise FileNotFoundError("fgj")
    with contextlib.redirect_stdout(io.StringIO()):
        try:
            if wrote(missing, "w", "DELETE", "x", timeout=7):
                bad.append("a write fgj never ran read as confirmed")
        except OSError as err:
            bad.append(f"a write fgj never ran raised {err!r}")
    words = "queue: the forge did not list the labels"
    for answer, said, key in (({"message": "database is locked"}, f"{words}: database is locked", None),
                              ("bad gateway", f"{words}: bad gateway", None), (None, f"{words}: None", None),
                              ({"total_count": 0}, f"{words}: {{'total_count': 0}}", "workflow_runs")):
        try:
            got = listed(answer, words, key)
            bad.append(f"{answer!r} read as the listing {got!r}")
        except Unanswered as err:
            if str(err) != said:
                bad.append(f"{answer!r} said {err} where the caller says {said}")
    if listed([], words) != [] or listed({"workflow_runs": []}, words, "workflow_runs") != []:
        bad.append("an empty listing read as a failed one")
    pages = []
    same = lambda method, url, body: pages.append(url) or [{"number": 1}, {"number": 2}]
    if list(itertools.islice(paged(same, "repos/o/r/pulls?state=open"), 10)) != [{"number": 1}, {"number": 2}] or len(pages) != 2:
        bad.append(f"a forge that ignores `page` was read {len(pages)} times")

    def slow(method, path, payload=None, timeout=None):
        raise subprocess.TimeoutExpired("fgj", timeout)
    if answered(slow, "GET", "user", timeout=9) != {"message": "no answer within 9 s"}:
        bad.append("a forge that did not answer read as an answer")
    # A write is moved only once the forge confirmed it: a refusal and a silence are each falsy and say which, in the forge's words.
    for answer, ok, said in (({"message": "database is locked"}, False, "refused: database is locked"), (None, False, "refused: 404"),
                             (subprocess.TimeoutExpired("fgj", 9), False, "unanswered within 9 s"), ({"message": ""}, True, ""), ([{"id": 1}], True, "")):
        def write(method, path, payload=None, timeout=None, answer=answer):
            if isinstance(answer, Exception):
                raise answer
            return answer
        with contextlib.redirect_stdout(io.StringIO()) as printed:
            got = wrote(write, "#7's label queue off", "DELETE", "x", timeout=9)
        if bool(got) != ok or not ok and (said not in str(got) or f"#7's label queue off: {said}" not in printed.getvalue()):
            bad.append(f"a write answered {answer!r} read as {got!r}, saying {printed.getvalue()!r}")
    seeds =(("bare", lambda method, path, payload=None, timeout=None: [], untimed_caller, True),
             ("kwargs", lambda method, path, *a, **k: [], untimed_caller, True),
             ("bounded", lambda method, path, payload=None, timeout=None: [], lambda transport: transport("GET", "user", timeout=5), False))
    for name, stand_in, call, unbounded in seeds:
        fake = type(sys)("forge_pr")
        fake.fgj_api = stand_in
        with mock.patch.dict(sys.modules, {"forge_pr": fake}), contextlib.redirect_stdout(io.StringIO()) as said:
            try:
                with watched():
                    call(fake.fgj_api)
                stopped = None
            except SystemExit as err:
                stopped = err.code
        named = "(untimed_caller) called the forge with no timeout" in said.getvalue()
        if (stopped == 1 and named) != unbounded:
            bad.append(f"the recorder on a {name} stand-in stopped {stopped} saying {said.getvalue().strip()!r}")
    for err in bad:
        print(f"FAIL forge selfcheck: {err}")
    if bad:
        return 1
    print("ok   forge selfcheck")
    return 0


if __name__ == "__main__":
    sys.exit(selfcheck() if "--selfcheck" in sys.argv[1:] else 2)
