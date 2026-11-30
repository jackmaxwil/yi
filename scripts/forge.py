#!/usr/bin/env python3
"""The one place the bot scripts reach the forge.

Transport is `fgj`, because fgj already holds the login and trusts the estate's CA; python's urllib
does not. Every call names its timeout, and nothing here defaults to forever: an unbounded forge call
is what hung `cmd_rerun` before #2379. This module imports none of the bot scripts, which import it.
"""
import json
import subprocess
import sys

HOST = "git.example.invalid"


class Unanswered(Exception):
    """The forge, or a model, did not answer; the words are the caller's own."""


def fgj(command, *, timeout, **options):
    """Run one `fgj` command, bounded by `timeout` seconds; TimeoutExpired when it did not answer."""
    if timeout is None:
        raise TypeError(f"a forge call names its timeout: {' '.join(command[:3])}")
    return subprocess.run(command, capture_output=True, text=True, check=False, timeout=timeout, **options)


def api(method, path, payload=None, *, timeout):
    """A missing resource is None, the way check_pr_metadata's transport expects.

    fgj prints the response body on stdout whatever the status and `HTTP <code>` on
    stderr with exit 1 when it is not 2xx, so a 404 is read from stderr, not parsed."""
    command = ["fgj", "api", "--hostname", HOST, "-X", method, path.lstrip("/")]
    body = None
    if payload is not None:
        command += ["--input", "-"]
        body = json.dumps(payload)
    out = fgj(command, input=body, timeout=timeout)
    if out.returncode and "HTTP 404" in out.stderr:
        return None
    text = (out.stdout or out.stderr).strip()
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        return {"message": text}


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


# The scripts whose forge calls the selfcheck watches; forge_tracking and forgejo_pr_comment take a transport
# as a parameter instead, so their own selfchecks already stand in for the forge.
CALLERS = ("forge_pr", "pr_review", "pr_autofix", "pr_queue", "bot_meter", "runner_retry", "owners", "intake/bridge")
BOTS = ("forge_pr", "pr_review", "pr_autofix", "pr_queue", "bot_meter", "runner_retry", "owners", "bridge", "forge_tracking",
        "forgejo_pr_comment", "record_changes")


def trace(script, out):
    """Run `script --selfcheck`, writing every call into the transport or the stand-in a selfcheck put in its place,
    as (file, line, caller, timeout). A call from selfcheck code itself, or under a check turned `off`, is a mutant's."""
    import os, runpy, threading

    calls, here = [], sys.modules[__name__]

    def transports():
        codes = {here.api.__code__}
        for name in ("forge_pr", "__main__"):
            bound = getattr(sys.modules.get(name), "fgj_api", None)
            codes |= {bound.__code__} if hasattr(bound, "__code__") else set()
        return codes

    def timeout_of(frame):
        code, names = frame.f_code, frame.f_code.co_varnames
        given, at = frame.f_locals, code.co_argcount + code.co_kwonlyargcount
        if "timeout" in names[:at]:
            return given["timeout"]
        positional, keyword = [given[name] for name in names[:code.co_argcount]], {}
        if code.co_flags & 4:
            positional, at = positional + list(given[names[at]]), at + 1
        if code.co_flags & 8:
            keyword = given[names[at]]
        return positional[3] if len(positional) > 3 else keyword.get("timeout")

    def hook(frame, event, arg):
        if event != "call" or frame.f_code not in transports():
            return
        caller = frame.f_back
        while caller.f_code is here.answered.__code__:
            caller = caller.f_back
        stack, up = [], caller
        while up:
            stack.append(up)
            up = up.f_back
        if any(up.f_locals.get("off") for up in stack if up.f_code.co_name != "<module>") or "selfcheck" in caller.f_code.co_qualname:
            return
        calls.append((os.path.relpath(caller.f_code.co_filename), caller.f_lineno, caller.f_code.co_qualname, timeout_of(frame)))

    sys.argv = [script, "--selfcheck"]
    sys.path.insert(0, os.path.dirname(os.path.abspath(script)))
    threading.setprofile(hook)
    sys.setprofile(hook)
    try:
        runpy.run_path(script, run_name="__main__")
    except SystemExit as err:
        code = err.code
    else:
        code = 0
    finally:
        sys.setprofile(None)
        threading.setprofile(None)
        with open(out, "w") as file:
            json.dump(calls, file)
    sys.exit(code)


def watched_calls(bad):
    """Every bot script's selfcheck, run again with its transport calls recorded and a forge stand-in that refuses."""
    import os, pathlib, tempfile

    scripts = pathlib.Path(__file__).resolve().parent
    with tempfile.TemporaryDirectory() as tmp:
        fake = pathlib.Path(tmp) / "fgj"
        fake.write_text(f"#!/bin/sh\necho \"fgj $*\" >> {tmp}/reached\nexit 97\n")
        fake.chmod(0o755)
        env = dict(os.environ, PATH=f"{tmp}{os.pathsep}{os.environ.get('PATH', '')}")
        runs = {name: subprocess.Popen([sys.executable, "-c", f"import sys; sys.path.insert(0, {str(scripts)!r}); import forge; "
                                        f"forge.trace({str(scripts / name) + '.py'!r}, {tmp + '/' + name.replace('/', '_')!r})"],
                                       cwd=scripts.parent, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
                for name in CALLERS}
        calls = []
        for name, run in runs.items():
            said, _ = run.communicate(timeout=900)
            if run.returncode:
                bad.append(f"{name} --selfcheck under the call recorder exited {run.returncode}: {said.strip()[-300:]}")
                continue
            calls += [tuple(call) for call in json.load(open(f"{tmp}/{name.replace('/', '_')}"))]
        reached = pathlib.Path(tmp) / "reached"
        if reached.exists():
            bad.append(f"a selfcheck reached the forge: {reached.read_text().splitlines()[:3]}")
    bad += [f"{path}:{line} ({caller}) called the forge with no timeout" for path, line, caller, timeout in sorted(set(calls)) if timeout is None]
    return calls


def imports(name):
    """The bot scripts `name` loads, read from a fresh interpreter's modules after importing it."""
    import pathlib

    scripts = pathlib.Path(__file__).resolve().parent
    out = subprocess.run([sys.executable, "-c", f"import sys; sys.path[:0] = [{str(scripts)!r}, {str(scripts / 'intake')!r}, "
                          f"{str(scripts / 'guardrails')!r}]; import {name}; print(' '.join(sorted(sys.modules)))"],
                         capture_output=True, text=True, check=False, timeout=60)
    if out.returncode:
        raise RuntimeError(f"import {name}: {out.stderr.strip()[-300:]}")
    return set(out.stdout.split()) & set(BOTS) - {name}


def selfcheck():
    import itertools
    from unittest import mock

    bad, ran = [], []
    if loaded := imports("forge"):
        bad.append(f"the forge module imports the bot scripts {sorted(loaded)}, which import it")
    with mock.patch.object(subprocess, "run", lambda *a, **k: ran.append(k.get("timeout")) or subprocess.CompletedProcess(a, 0, "[]", "")):
        for call in (lambda: api("GET", "user"), lambda: api("GET", "user", timeout=None), lambda: fgj(["fgj", "pr"], timeout=None)):
            try:
                call()
                bad.append("a forge call with no timeout ran")
            except TypeError:
                pass
        if api("GET", "user", timeout=7) != [] or ran != [7]:
            bad.append(f"a bounded call did not reach fgj with its timeout: {ran}")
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
    # The recorder reruns every selfcheck through the pieces above, so it waits on them: a broken `paged` never ends.
    calls = [] if bad else watched_calls(bad)
    if not bad and len({call[:3] for call in calls}) < 25:
        bad.append(f"the selfchecks reached only {len({call[:3] for call in calls})} forge call sites, so the recorder saw nothing")
    for err in bad:
        print(f"FAIL forge selfcheck: {err}")
    if bad:
        return 1
    print("ok   forge selfcheck")
    return 0


if __name__ == "__main__":
    sys.exit(selfcheck() if "--selfcheck" in sys.argv[1:] else 2)
