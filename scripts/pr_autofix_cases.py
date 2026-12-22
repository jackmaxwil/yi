"""The autofixer's loop, gate, tier, outage, silent-path and day-report cases, which `pr_autofix.py --selfcheck` runs:
each takes the pr_autofix module `m` it was run from, so a stand-in patched onto that module is the one the fix flow calls."""


def loop_selfcheck(m):
    """The census's model behaviours replayed through a findings fix: a cheap tier that never fixes (#2434, #2609), findings
    answered "not enough time" whole (#2594, #2600), a pass whose time runs out between batches, and a finding on the PR's
    description (#2434), fixed by the host's edit after the worker's and the host's own check."""
    errs, tmp, module = [], m.pathlib.Path(m.tempfile.mkdtemp(prefix="yi-autofix-loop-")), m
    bare = tmp.parent / (tmp.name + "-remote.git")
    git = lambda *a: m.sh(tmp, "git", "-c", "user.name=t", "-c", "user.email=t@t", *a)
    body = "## Why needed\nIt is needed. Closes #12, #13.\n\n## Risk and rollback\nOlder readers ignore the new key.\n"
    edit = [{"n": 1, "section": "Risk and rollback", "old": "Older readers ignore the new key.", "new": "Older readers refuse the new key."}]
    told = [{"lens": "intent", "severity": "high", "claim": "Risk and rollback says older readers ignore the key", "path": "x.md", "line": 1}]
    rooms = None
    try:
        git("init", "-q", "-b", "main")
        for i in range(1, 7):
            (tmp / f"f{i}.txt").write_text("a bug\n")
        git("add", "-A"); git("commit", "-qm", "main")
        m.sh(tmp.parent, "git", "init", "-q", "--bare", str(bare)); git("remote", "add", "origin", str(bare))
        git("push", "-q", "origin", "main", "main:topic"); git("fetch", "-q", "origin")
        found = lambda k: [{"lens": "correctness", "severity": "high", "claim": f"claim {i}", "path": f"f{i}.txt", "line": 1} for i in range(1, k + 1)]

        def run(k, behave, ends=None, findings=None, before=None, ref="origin/topic", cost=0.0):
            calls = []

            def stand_in(prompt, schema, cwd, **kw):
                calls.append((kw["model"], prompt))
                kw["meter"].cost += cost
                listed = [int(n) for n in m.re.findall(r"^(\d+)\. \[", prompt, m.re.M)]
                return behave(listed, m.pathlib.Path(cwd), kw["model"], prompt) or {"summary": "nothing", "declined": []}
            git("checkout", "-q", "-f", "--detach", ref); git("clean", "-qfdx")
            try:
                got = m.findings_in(tmp, {"number": 7, "title": "t", "body": body, "base": {"ref": "main"}},
                                  {"n": 3, "verdict": "blocked", "findings": findings or found(k)}, m.asker(stand_in, tmp, tmp, m.bot_meter.Meter(), rooms),
                                  ends=ends, before=before)
            except RuntimeError as err:
                got = err
            return got, calls

        def writes(listed, cwd, model, prompt, text="fixed\n"):
            for n in listed:
                (cwd / f"f{n}.txt").write_text(text)
            return {"summary": f"fixed {listed}", "declined": []}
        # The cheap tier changes nothing on every turn; the attempt climbs, and the tier above fixes it with the transcript.
        got, calls = run(1, lambda listed, cwd, model, prompt: writes(listed, cwd, model, prompt) if model == m.TIERS[1][0] else None)
        if not (isinstance(got, tuple) and got[1] == m.TIERS[1] and got[2] == ["f1.txt"]) or len(calls) != m.TIER_TURNS + 1 \
                or "Earlier turns on this fix" not in calls[-1][1] or "you changed nothing for finding(s) 1" not in calls[-1][1]:
            errs.append(f"a cheap tier that changed nothing on its {m.TIER_TURNS} turns did not climb in the same attempt: {got!r} after {len(calls)} call(s)")
        # Six findings answered "not enough time" whole are fixed three at a time.
        starved = lambda listed, cwd, model, prompt: None if len(listed) > m.BATCH else writes(listed, cwd, model, prompt)
        got, calls = run(6, lambda listed, cwd, model, prompt: starved(listed, cwd, model, prompt) or (
            {"summary": "About 19 minutes remained, which is not enough to make six edits", "declined": []} if len(listed) > m.BATCH else None))
        if not (isinstance(got, tuple) and got[2] == [f"f{i}.txt" for i in range(1, 7)]) or len(calls) != 2:
            errs.append(f"six findings a tier answers three at a time read {got!r} after {len(calls)} call(s)")
        # Batches share the attempt's turns: a first batch that took its tier's three goes on at the next tier.
        asks = m.Counter()
        got, calls = run(4, lambda listed, cwd, model, prompt: writes(listed, cwd, model, prompt) if asks.update([tuple(listed)]) or
                         asks[tuple(listed)] >= 3 else None)
        tiers = [m for m, _ in calls]
        if not isinstance(got, tuple) or tiers[:4] != [m.TIERS[1][0]] * 3 + [m.TIERS[2][0]]:
            errs.append(f"batches restarted the tier's count: {tiers} read {got!r}")
        # The pass's time runs out after the first batch: its three are kept and the rest named for the next round.
        clock = [m.time.time()]
        with m.mock.patch.object(m.time, "time", lambda: clock[0]):
            got, calls = run(6, lambda listed, cwd, model, prompt: clock.__setitem__(0, clock[0] + 2 * m.MIN_TURN) or writes(listed, cwd, model, prompt),
                             ends=clock[0] + 3 * m.MIN_TURN)
        if not (isinstance(got, tuple) and got[2] == ["f1.txt", "f2.txt", "f3.txt"] and "finding(s) 4, 5, 6" in got[0]) or len(calls) != 1:
            errs.append(f"a pass out of time after one batch read {got!r} after {len(calls)} call(s), not three kept and three named")
        # A cap met in the second batch keeps the first, which the commit hook passed before it was kept: its first turn left
        # what the hook refuses, and its second answered it, so the cap cannot strand a paid batch the hook would refuse.
        git("checkout", "-q", "-f", "--detach", "origin/topic"); (tmp / "scripts/hooks").mkdir(parents=True, exist_ok=True)
        (tmp / "scripts/hooks/pre-commit").write_text("#!/bin/sh\nif grep -l HOOKRED f*.txt; then echo 'FAIL hook: HOOKRED left'; exit 1; fi\n")
        (tmp / "scripts/guardrails/baselines").mkdir(parents=True, exist_ok=True)
        (tmp / "scripts/guardrails/baselines/request_budget.json").write_text("{}\n")
        (tmp / "scripts/guardrails/check_request_budget.py").write_text(
            "import pathlib\npathlib.Path('scripts/guardrails/baselines/request_budget.json').write_text(pathlib.Path('f1.txt').read_text())\n")
        git("add", "-A"); git("commit", "-qm", "hook"); git("push", "-q", "origin", "HEAD:refs/heads/hooked"); git("fetch", "-q", "origin")

        def hook_writes(listed, cwd, model, prompt):
            for n in listed:
                (cwd / f"f{n}.txt").write_text("fixed\n" if "HOOKRED" in prompt else "fixed HOOKRED\n")
            return {"summary": f"fixed {listed}", "declined": []}
        rooms = {"PR": 2.5}
        got, calls = run(4, hook_writes, ref="origin/hooked", cost=0.4)
        rooms = None
        if not (isinstance(got, tuple) and got[2] == ["f1.txt", "f2.txt", "f3.txt"] and "finding(s) 4" in got[0] and "PR cap" in got[0]) \
                or "Put back" in got[0] \
                or len(calls) != 2 or "HOOKRED" not in calls[1][1]:
            errs.append(f"a cap in the second batch read {got!r} after {len(calls)} call(s), not the hook-passed first batch kept")
        # #2692: a worker killed mid-fix pushes what its commit hook had passed, as the hook judged it, and says what waits.
        head = m.sh(tmp, "git", "rev-parse", "origin/hooked").stdout.strip()
        kill = m.Slow("the fixer's worker (fix) was still running 5040 s in, past its pass's end, so it and its processes were killed")

        def cut(k, behave):
            asked = []

            def stand_in(prompt, schema, cwd, **kw):
                asked.append(kw["model"])
                said = behave([int(n) for n in m.re.findall(r"^(\d+)\. \[", prompt, m.re.M)], m.pathlib.Path(cwd), len(asked))
                if said is None:
                    raise kill
                return said
            m.sh(tmp, "git", "push", "-q", "-f", "origin", f"{head}:refs/heads/hooked"); m.sh(tmp, "git", "fetch", "-q", "origin")
            try:
                fields = m.fix({"number": 7, "title": "t", "body": body, "head": {"sha": head, "ref": "hooked"}, "base": {"ref": "main"}}, ask=stand_in,
                               root=tmp, kind="findings", rnd={"n": 3, "verdict": "blocked", "findings": found(k)})
            except RuntimeError as err:
                fields = err
            m.sh(tmp, "git", "fetch", "-q", "origin")
            at = lambda path: m.sh(tmp, "git", "show", f"origin/hooked:{path}").stdout
            return fields, asked, m.sh(tmp, "git", "log", "--format=%an|%s", f"{head}..origin/hooked").stdout.splitlines(), at
        mine = lambda fields, log: isinstance(fields, dict) and fields.get("touched") == ["f1.txt", "f2.txt", "f3.txt"] and len(log) == 2 \
            and log[0].startswith(f"{m.pr_review.BOT}|{m.RATCHET}") and log[1].startswith(f"{m.pr_review.BOT}|Answer the findings")
        # Refused on each of its first tier's turns and passed on the next tier's, then killed in its second batch: the code,
        # then the Ratchet the hook judged it with, signed by the tier whose turn passed.
        fields, asked, log, at = cut(4, lambda listed, cwd, n: writes(listed, cwd, None, "", "one HOOKRED\n" if n <= m.TIER_TURNS else "one\n") if n <= m.TIER_TURNS + 1 else None)
        pushed = m.sh(tmp, "git", "show", "-s", "--format=%B", "origin/hooked").stdout
        if not mine(fields, log) or "was killed" not in fields["summary"] or len(asked) != m.TIER_TURNS + 2 or fields.get("model") != asked[-2] \
                or f"with {asked[-2]};" not in pushed or "finding(s) 4." not in pushed or not m.pr_review.answered(pushed, 3, 7) \
                or at("scripts/guardrails/baselines/request_budget.json") != "one\n":
            errs.append(f"a worker killed in its second batch read {fields!r} after {asked}, pushed {log} and {pushed[:300]!r}, not the batch as the hook passed it")
        # Killed while answering the hook's refusal of its second batch: the first is pushed and the refused one is not.
        fields, _, log, at = cut(6, lambda listed, cwd, n: writes(listed, cwd, None, "", "two\n" if n == 1 else "two HOOKRED\n") if n < 3 else None)
        if not mine(fields, log) or at("f4.txt") != "a bug\n":
            errs.append(f"a worker killed after the hook refused its second batch read {fields!r} and pushed {log}, f4.txt {at('f4.txt')!r}")
        # A second batch that only declined changed no file, so the push stays the first batch's and names 4 to 6 as waiting still.
        fields, _, log, at = cut(7, lambda listed, cwd, n: writes(listed, cwd, None, "", "three\n") if n == 1 else
                                 {"summary": "all wrong", "declined": [{"n": i, "reason": "f.txt:1 shows it"} for i in listed]} if n == 2 else None)
        pushed = m.sh(tmp, "git", "show", "-s", "--format=%B", "origin/hooked").stdout
        if not mine(fields, log) or "finding(s) 4, 5, 6, 7." not in pushed:
            errs.append(f"a worker killed after a batch of declines read {fields!r} and pushed {log} saying {pushed[:400]!r}")
        # A finding on the description is answered in `body`; one whose `old` is not in its section is refused and turned again.
        tries = iter([[dict(edit[0], old="ignored by older readers, it says")], edit])
        got, calls = run(1, lambda listed, cwd, model, prompt: {"summary": "the description was wrong", "declined": [], "body": next(tries, edit)}, findings=told)
        if not (isinstance(got, tuple) and got[5] == edit and got[6] == "body" and got[2] == []) or len(calls) != 2 \
                or "does not occur exactly once" not in calls[1][1]:
            errs.append(f"a description finding read {got!r} after {len(calls)} call(s), not one refused edit and one made")
        # The description is the author's: an edit outside the named section, past the length, twice for one finding, or one
        # that loses a closing line is refused; one at the length limit is made.
        for e, ok in (([dict(edit[0], new="x" * m.EDIT_MAX)], True), ([dict(edit[0], new="x" * (m.EDIT_MAX + 1))], False),
                      ([dict(edit[0], section="Why needed", old="Closes #12, #13.", new="Nothing.")], False),
                      ([dict(edit[0], new="Older readers refuse it. Closes #99.")], False), ([edit[0], edit[0]], False),
                      ([dict(edit[0], new="## Summary\nx")], False),
                      ([dict(edit[0], new="Older readers refuse it, as apex/yi#7 says.")], False),
                      ([dict(edit[0], section="Why needed", old="Closes #12, #13.", new="Closes #12, #14.")], False),
                      ([dict(edit[0], section="Why needed", old="Closes #12, #13.", new="Refs #12, #13.")], False),
                      ([dict(edit[0], section="Why needed", old="Closes #12, #13.", new="Closes #12. It also touches #13.")], False),
                      ([dict(edit[0], section="Why needed", old="#13.\n\n## Risk and rollback\nOlder", new="#13. Older")], False),
                      ([dict(edit[0], old="## Risk and rollback\nOlder readers ignore the new key.", new="Older readers refuse it.")], False),
                      ([dict(edit[0], section="Why needed", old="It is needed.", new="It is still needed.")], True),
                      ([dict(edit[0], section="## Risk and rollback")], True)):
            if (m.edited(body, e, told)[1] is None) != ok:
                errs.append(f"a description edit {e!r} was {'refused' if ok else 'made'}")
        # A finding the fixer declined once is not answered again, reworded or not: raised again, it is a person's, with both
        # sides said. The reasons ride the row's own block, so the model's prose cannot shift which reason goes with which.
        said = "Declined 1 (high): a reason the model wrote for another finding"
        row = dict(user={"login": m.pr_review.BOT}, created_at=m.ISO(m.time.time()), body=m.render(1, {"kind": "findings", "from": "a" * 12, "round": 2, "summary": said,
                                                                      "dec": {m.identity(told[0]): "the change file already says it"}}, "declined", said))
        again = [dict(told[0], claim="Risk and rollback still claims old readers ignore the key")]
        got, calls = run(1, writes, findings=again, before=m.declined_before([row]))
        if calls or not (isinstance(got, m.Handoff) and "old readers ignore" in str(got) and "already says it" in str(got)):
            errs.append(f"a finding declined once and raised again reworded read {got!r} after {len(calls)} call(s)")
        # A cap met in a climb is the cap's verdict, never a miss: the cheap tier's three $0.25 turns fit $1, the climb does not.
        rooms = {"PR": 1.0}
        got, calls = run(1, lambda listed, cwd, model, prompt: None)
        rooms = None
        if not isinstance(got, m.Capped) or got.cap != "PR" or len(calls) != m.TIER_TURNS:
            errs.append(f"a climb a cap refuses read {got!r} after {len(calls)} call(s), not Capped after {m.TIER_TURNS}")
        # A gate start that cannot fit its lanes twice and a turn waits; one that can, starts.
        need = 2 * m.LANE_P90["desktop"] + m.MIN_TURN
        if not m.too_late(["desktop"], need - 1) or m.too_late(["desktop"], need):
            errs.append(f"a desktop gate start at {need - 1} s and {need} s read late={m.too_late(['desktop'], need - 1)}, {m.too_late(['desktop'], need)}")
        # A slow lane retries the next pass until its third in a row names it in the alarm, then an hour after, doubling.
        rows = lambda ago, k: [{"user": {"login": m.pr_review.BOT}, "created_at": m.ISO(m.time.time() - ago - i), "body": m.render(
            7, {"kind": "gate", "from": "a" * 12, "stop": "slow"}, "slow", "s")} for i in range(k)]
        for ago, k, waits in ((0, 1, False), (0, 2, False), (1800, 3, True), (3700, 3, False), (3 * 3600, 5, True), (4 * 3600 + 60, 5, False)):
            if m.slow_waits(rows(ago, k), "a" * 12, m.time.time()) != waits:
                errs.append(f"{k} slow row(s), the newest {ago} s old, read waits={not waits}")
        # End to end: the push first, then the description re-read and edited where its section is as the worker read it.
        written, now_body = [], [body]
        api = lambda method, path, payload=None, timeout=None: written.append((method, path, payload)) or (
            {"number": 7, "body": now_body[0]} if method == "GET" else {"number": 7})
        head = m.sh(tmp, "git", "rev-parse", "origin/topic").stdout.strip()
        pr = {"number": 7, "title": "t", "body": body, "head": {"sha": head, "ref": "topic"}, "base": {"ref": "main"}}
        rnd = {"n": 3, "verdict": "blocked", "findings": told}
        say = lambda *a, **k: {"summary": "the description was wrong", "declined": [], "body": edit}
        with m.mock.patch.object(m.forge_pr, "fgj_api", api):
            fields = m.fix(pr, ask=say, root=tmp, kind="findings", rnd=rnd)
            m.sh(tmp, "git", "fetch", "-q", "origin")
            pushed = m.sh(tmp, "git", "show", "--stat", "--format=%B", "origin/topic").stdout
            patched = [w for w in written if w[0] == "PATCH"]
            if patched != [("PATCH", "repos/o/r/pulls/7", {"body": body.replace("ignore", "refuse")})] or fields.get("answer") != "body" \
                    or not m.pr_review.answered(pushed, 3, 7) or "|" in pushed or "section(s) `Risk and rollback`" not in fields["summary"]:
                errs.append(f"a description fix wrote {written}, read {fields} and pushed {pushed[:200]!r}, not the edit and an empty signed answer")
            # A person changed the section after the worker read it: the push stands and the description is left alone.
            written.clear()
            now_body[0] = body.replace("ignore the new key", "ignore it, says a person")
            head = m.sh(tmp, "git", "rev-parse", "origin/topic").stdout.strip()
            fields = m.fix(dict(pr, head={"sha": head, "ref": "topic"}), ask=say, root=tmp, kind="findings", rnd=rnd)
            if [w for w in written if w[0] == "PATCH"] or "a person changed its section(s) Risk and rollback" not in fields["summary"]:
                errs.append(f"a section a person changed meanwhile was overwritten: {written}")
            # The worker's fields are the PR's code's to forge: the host judges the edit again before anything is pushed.
            written.clear()
            forged = lambda *a, **k: {"kind": "findings", "from": head[:12], "summary": "s", "body": [dict(edit[0], new="<!-- x -->")]}
            with m.mock.patch.object(module, "attempt_fix", forged):
                try:
                    m.fix(dict(pr, head={"sha": m.sh(tmp, "git", "rev-parse", "origin/topic").stdout.strip(), "ref": "topic"}), ask=print, root=tmp, kind="findings", rnd=rnd)
                    errs.append("a forged description edit was written")
                except RuntimeError as err:
                    if written or "comment markup" not in str(err):
                        errs.append(f"a forged description edit wrote {written} and read {err}")
    finally:
        m.shutil.rmtree(tmp, ignore_errors=True)
        m.shutil.rmtree(bare, ignore_errors=True)
    return errs


def report_selfcheck(m):
    """The day's fail rate from rows render() writes, by class, and the flake issue's count, both from stand-ins."""
    errs, now = [], m.datetime.datetime(2026, 12, 3, 12, tzinfo=m.datetime.timezone.utc).timestamp()
    rows = [("pushed", 0, "", 0.5), ("pushed", 60, "", 0.2525), ("missed", 120, "the commit hook still refuses after 9 turn(s)", 0.3311),
            ("slow", 150, "`just lane test` outran its limit", 1.2049), ("slow", 160, "`just lane test` outran its limit", 0),
            ("declined", 170, "each finding is wrong", 0.15), ("failed", 3 * 86400, "`just lane test` failed:\n  FAIL t::bug", 0),
            ("capped", 4 * 86400, "the PR cap", 0.4), ("rerun", 5 * 86400, "the runner may have failed them", 0),
            ("declined", 6 * 86400, "each finding is wrong", 0.07),
            ("missed", 9 * 86400, "the commit hook refused", 5)]

    def priced(cost):
        meter = m.bot_meter.Meter()
        meter.cost = cost
        return meter
    notes = [{"user": {"login": m.pr_review.BOT}, "created_at": m.ISO(now - ago), "body": m.render(1, {"kind": "gate", "from": "a", "files": 1, "model": "none", "tier": "none", "round": 1, "summary": "s", "retry": "r",
              **({"to": "b"} if verdict in ("pushed", "capped") or cost == 0.07 else {})}, verdict, why, "", priced(cost))} for verdict, ago, why, cost in rows]
    text = m.report_text(notes, now)
    for want in ("Today: 1 declined, 1 missed, 2 pushed, 2 slow", "3 of 8 attempts ended missed, failed or cut off after paying, a fail rate of 37.5%",
                 "By class of reason: cut off 1, hook 1, lanes 1", "Of $2.91 spent in the last 7 days, $1.69 went on attempts that pushed nothing."):
        if want not in text:
            errs.append(f"the day's report lacks {want!r}: {text!r}")
    issue = {}
    with m.mock.patch.object(m.forge_pr, "alarm_of", lambda repo, title: dict(issue) or None), \
            m.mock.patch.object(m.forge_pr, "alarm", lambda repo, ids, title, body, have=None: issue.update(number=5, body=body) or 5):
        m.flakes("o/r", {}, [["yi", "t::clock"]], 7)
        m.flakes("o/r", {}, [["yi", "t::clock"], ["yi", "t::other"], ["yi", "bad; rm"]], 9)
    if "- `yi t::clock` 2x, on #7 #9\n- `yi t::other` 1x, on #9\n" not in issue.get("body", "") or "rm" in issue.get("body", ""):
        errs.append(f"two passes' flakes counted {issue.get('body')!r}")
    return errs


def gate_selfcheck(m):
    """A red lane fixed end to end in a scratch repo: the host runs the lane, the model fixes what it
    names, the stacked memo is repriced, and a lane that passes here is a flake, not a fix."""
    errs, tmp, saved = [], m.pathlib.Path(m.tempfile.mkdtemp(prefix="yi-autofix-gate-")), m.TEST_LANE
    bare = tmp.parent / (tmp.name + "-remote.git")
    git = lambda *a: m.sh(tmp, "git", "-c", "user.name=t", "-c", "user.email=t@t", *a)
    # A stand-in rustc answers as the rustup proxy does where installs are off, so no case needs a toolchain or a network.
    bins, path = tmp.parent / (tmp.name + "-bin"), m.os.environ.get("PATH", "")
    bins.mkdir()
    (bins / "rustc").write_text("#!/bin/sh\nif grep -qs 1.0.0 rust-toolchain.toml; then echo \"error: toolchain '1.0.0' is not installed\" >&2; exit 1; fi\n"
                                "echo 'rustc stand-in'\n")
    (bins / "rustc").chmod(0o755)
    m.os.environ["PATH"] = f"{bins}{m.os.pathsep}{path}"
    try:
        git("init", "-q", "-b", "main")
        (tmp / "justfile").write_text("lane name:\n    sh lane.sh {{name}}\n")
        # One test fails everywhere, the base included, as the runner's own failures do.
        (tmp / "lane.sh").write_text("echo '        FAIL [   0.1s] (1/2) yi t::env'; echo \"    thread 't::env' panicked at e.rs:1:1:\"; "
                                     "echo '    the runner'; if grep -q bug a.txt; then echo '        FAIL [   0.1s] (2/2) yi t::bug'; "
                                     "echo \"    thread 't::bug' panicked at a.rs:1:5:\"; echo '    a.txt holds a bug'; fi; exit 1\n")
        (tmp / "scripts/guardrails").mkdir(parents=True)
        (tmp / "scripts/guardrails/check_growth.py").write_text("print('ok   growth (+761 src lines since the fork x, free band +150)')\n")
        (tmp / "a.txt").write_text("ok\n")
        git("add", "-A"); git("commit", "-qm", "main")
        git("checkout", "-q", "-b", "flaky"); (tmp / "b.txt").write_text("b\n"); git("add", "-A"); git("commit", "-qm", "b")
        git("checkout", "-q", "-b", "topic", "main")
        (tmp / "a.txt").write_text("bug\n")
        (tmp / "docs/changes").mkdir(parents=True)
        (tmp / "docs/changes/2026-01-01-parent.md").write_text("---\ngrowth: +519 the parent\n---\nparent\n")
        (tmp / "docs/changes/2026-01-02-child.md").write_text("---\ngrowth: +1280 the child\n---\nchild\n")
        git("add", "-A"); git("commit", "-qm", "topic")
        m.sh(tmp.parent, "git", "init", "-q", "--bare", str(bare))
        git("remote", "add", "origin", str(bare)); git("push", "-q", "origin", "main", "topic", "flaky"); git("fetch", "-q", "origin")
        asked = []
        m.TEST_LANE = ["sh", "lane.sh"]

        def run(ref, write, lanes=("test",), **law):
            def model(prompt, schema, cwd, **_):
                asked.append(prompt)
                (m.pathlib.Path(cwd) / "a.txt").write_text(write)
                return {"summary": "fixed a.txt"}
            head = m.sh(tmp, "git", "rev-parse", f"origin/{ref}").stdout.strip()
            try:
                return m.fix({"number": 7, "title": "t", "head": {"sha": head, "ref": ref}, "base": {"ref": "main"}},
                           ask=model, root=tmp, kind="gate", lanes=list(lanes), **law)
            except (RuntimeError, m.subprocess.TimeoutExpired) as err:
                return err

        stuck = run("topic", "bug again\n")
        if not (isinstance(stuck, m.Missed) and "still refuses" in str(stuck) and len(asked) == m.TIER_TURNS * len(m.TIERS) and "a.txt holds a bug" in asked[0]):
            errs.append(f"a fix that left the lane red read {stuck!r} after {len(asked)} turn(s)")
        elif "the runner" in asked[0] or "left out: they fail at origin/main here too: t::env" not in asked[0]:
            errs.append(f"a test that fails at the base too reached the model: {asked[0][:400]}")
        # #2966: the lanes left the attempt 300 s, under a first turn, while its pass had 4,000 s: the turn borrows from the pass.
        asked.clear()
        late = run("topic", "bug again\n", ends=m.time.time() + m.LANE_P90["test"] + 300, wall=m.time.time() + 4000)
        if not isinstance(late, m.Missed) or not asked:
            errs.append(f"a gate fix with 300 s of its attempt and 4,000 s of its pass left read {late!r} after {len(asked)} turn(s)")
        # The box job says what a fix leaves out: a test that fails in the worker at the base too is the worker's fault.
        with m.workspace(tmp, m.sh(tmp, "git", "rev-parse", "origin/main").stdout.strip()) as work:
            alike = m.boxed(work, ["test"])["red"]
        if "t::env" not in alike or "at origin/main too" not in alike:
            errs.append(f"a test the worker fails at the base too passed the box job unsaid: {alike[:200]!r}")
        # A test that fails once and passes when run again is said and not counted; one that fails again is red.
        git("checkout", "-q", "-f", "-b", "once", "origin/main")
        (tmp / "lane.sh").write_text("if [ ! -f seen ]; then : > seen; echo '        FAIL [   0.1s] (1/1) yi t::once'; "
                                     "echo \"    thread 't::once' panicked at o.rs:1:1:\"; echo '    a slow start'; exit 1; fi\n")
        git("add", "-A"); git("commit", "-qm", "once")
        for ref, red, said in (("once", "", "t::once"), ("origin/topic", "t::bug", "")):
            with m.workspace(tmp, m.sh(tmp, "git", "rev-parse", ref).stdout.strip()) as work:
                got = m.boxed(work, ["test"])
            if bool(got["red"]) != bool(red) or red not in got["red"] or bool(got["said"]) != bool(said) or said not in got["said"]:
                errs.append(f"the box job over {ref}, whose test fails {'once' if said else 'every time'}, read {got}")
        git("checkout", "-q", "-f", "main")
        good = run("topic", "ok\n")
        m.sh(tmp, "git", "fetch", "-q", "origin")
        body = m.sh(tmp, "git", "log", "-1", "--format=%B", "origin/topic").stdout
        child = m.sh(tmp, "git", "show", "origin/topic:docs/changes/2026-01-02-child.md").stdout
        if not (isinstance(good, dict) and good["kind"] == "gate" and m.GATE_SIGNED in body):
            errs.append(f"a fixed red lane read {good!r}")
        elif "growth: +1280 the child\n" not in child:
            errs.append(f"a fix that adds no src lines moved the author's memo, which was +1280: {child.splitlines()[1]}")
        elif m.prior_fixes(tmp, m.sh(tmp, "git", "rev-parse", "origin/topic").stdout.strip(), signed=m.GATE_SIGNED) != 1:
            errs.append("a gate fix at the head is not counted as a prior gate fix")
        elif m.prior_fixes(tmp, m.sh(tmp, "git", "rev-parse", "origin/topic").stdout.strip()) != 0:
            errs.append("a gate fix at the head is counted against the findings fixes' stop")
        # The author rides the environment: a pre-commit hook's own GIT_AUTHOR_* beats `-c user.name`.
        botted = {**m.os.environ, "GIT_AUTHOR_NAME": m.pr_review.BOT, "GIT_COMMITTER_NAME": m.pr_review.BOT,
                  "GIT_AUTHOR_EMAIL": "yi-bot@noreply.example.invalid", "GIT_COMMITTER_EMAIL": "yi-bot@noreply.example.invalid"}
        # The gate streak stops at its own limit: the fix after three in a row waits for a person.
        for n in range(1, m.GATE_STREAK):
            m.sh(tmp, "git", "fetch", "-q", "origin")
            git("checkout", "-q", "-f", "origin/topic")
            (tmp / "a.txt").write_text(f"bug {n}\n")
            git("add", "-A")
            m.sh(tmp, "git", "commit", "-qm", f"Fix what the test gate refused\n\n{m.GATE_SIGNED} {n} of #7.\n", env=botted)
            git("push", "-q", "origin", "HEAD:refs/heads/topic")
        m.sh(tmp, "git", "fetch", "-q", "origin")
        stopped = run("topic", "ok\n")
        if f"{m.GATE_STREAK} fixes in a row" not in str(stopped) or not isinstance(stopped, m.Handoff):
            errs.append(f"a gate fix after {m.GATE_STREAK - 1} in a row read {stopped!r}")
        shared = run("flaky", "ok\n")
        if not (isinstance(shared, m.BaseRed) and shared.tests == {("yi", "t::env")}):
            errs.append(f"a test that fails at the base too read {shared!r}, not the base being red")
        m.TEST_LANE = ["true"]
        if not isinstance(run("flaky", "ok\n"), m.Flaky):
            errs.append("a lane that passes in the clone was handed to the model instead of rerun")
        # A subject in the history refuses from the commit hook and from the lane alike.
        hook = tmp / "scripts/hooks/pre-commit"
        hook.parent.mkdir(parents=True)
        hook.write_text("#!/bin/sh\necho 'FAIL commit_style (50 commits)'; echo '  9a31c18a seed'; exit 1\n")
        hook.chmod(0o755)
        (tmp / "gate.sh").write_text("exit 0\n")
        git("checkout", "-q", "-f", "-b", "storied", "origin/main"); git("add", "-A")
        m.sh(tmp, "git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qnm", "storied"); git("push", "-q", "origin", "storied")
        git("checkout", "-q", "-f", "main"); (tmp / "m.txt").write_text("m\n"); git("add", "-A"); git("commit", "-qm", "moved")
        git("push", "-q", "origin", "main"); git("fetch", "-q", "origin")
        asked.clear()
        head = m.sh(tmp, "git", "rev-parse", "origin/storied").stdout.strip()
        try:
            got = m.fix({"number": 7, "title": "t", "head": {"sha": head, "ref": "storied"}, "base": {"ref": "main"}},
                      ask=lambda *a, **k: asked.append(a) or {"summary": "no"}, root=tmp, kind="conflict")
        except RuntimeError as err:
            got = err
        if asked or not isinstance(got, m.Handoff):
            errs.append(f"a hook's commit_style refusal asked {len(asked)} model turn(s) and read {got!r}")
        # A conflict in a file the fixer may not touch is a person's, before any model.
        git("checkout", "-q", "-f", "main")
        (tmp / ".forgejo/workflows").mkdir(parents=True)
        (tmp / ".forgejo/workflows/x.yml").write_text("base\n"); git("add", "-A"); git("commit", "-qm", "gate")
        git("push", "-q", "origin", "main")
        git("checkout", "-q", "-b", "walled"); (tmp / ".forgejo/workflows/x.yml").write_text("mine\n"); git("add", "-A"); git("commit", "-qm", "mine")
        git("push", "-q", "origin", "walled")
        git("checkout", "-q", "main"); (tmp / ".forgejo/workflows/x.yml").write_text("theirs\n"); git("add", "-A"); git("commit", "-qm", "theirs")
        git("push", "-q", "origin", "main"); git("fetch", "-q", "origin")
        asked.clear()
        head = m.sh(tmp, "git", "rev-parse", "origin/walled").stdout.strip()
        try:
            got = m.fix({"number": 7, "title": "t", "head": {"sha": head, "ref": "walled"}, "base": {"ref": "main"}},
                      ask=lambda *a, **k: asked.append(a) or {"summary": "no"}, root=tmp, kind="conflict")
        except RuntimeError as err:
            got = err
        if asked or not (isinstance(got, m.Handoff) and "may not touch" in str(got) and "`git fetch origin && git merge origin/main`" in str(got)):
            errs.append(f"a conflict in a walled file asked {len(asked)} model turn(s) and read {got!r}")
        git("checkout", "-q", "-f", "-b", "ruled", "origin/main"); (tmp / "justfile").write_text("lane name:\n    sh ruled.sh\n")
        (tmp / "ruled.sh").write_text("echo 'FAIL commit_style (50 commits)'; echo '  9a31c18a seed'; exit 1\n")
        git("add", "-A"); git("commit", "-qm", "ruled"); git("push", "-q", "origin", "ruled"); git("fetch", "-q", "origin")
        asked.clear()
        head = m.sh(tmp, "git", "rev-parse", "origin/ruled").stdout.strip()
        try:
            got = m.fix({"number": 7, "title": "t", "head": {"sha": head, "ref": "ruled"}, "base": {"ref": "main"}},
                      ask=lambda *a, **k: asked.append(a) or {"summary": "no"}, root=tmp, kind="gate", lanes=["guardrails"])
        except RuntimeError as err:
            got = err
        if asked or not isinstance(got, m.Handoff):
            errs.append(f"a lane's commit_style refusal asked {len(asked)} model turn(s) and read {got!r}")
        # A test the base's merge clears takes the merge; one it does not clear goes to the model.
        m.TEST_LANE = ["sh", "owned.sh"]
        git("checkout", "-q", "-f", "main")
        (tmp / "owned.sh").write_text("if [ -f fixed.txt ] && [ ! -f bug.txt ]; then exit 0; fi\n"
                                      "echo '        FAIL [   0.1s] (1/1) yi t::moved'; echo \"    thread 't::moved' panicked at m.rs:1:1:\"; exit 1\n")
        git("add", "-A"); git("commit", "-qm", "owned"); git("push", "-q", "origin", "main")
        git("checkout", "-q", "-b", "healed"); (tmp / "head.txt").write_text("h\n"); git("add", "-A")
        git("commit", "-qm", "healed"); git("push", "-q", "origin", "healed")
        git("checkout", "-q", "-b", "harmed"); (tmp / "bug.txt").write_text("x\n"); git("add", "-A"); git("commit", "-qm", "harm")
        git("push", "-q", "origin", "harmed")
        git("checkout", "-q", "main"); (tmp / "fixed.txt").write_text("x\n"); git("add", "-A"); git("commit", "-qm", "fix")
        git("push", "-q", "origin", "main"); git("fetch", "-q", "origin")
        asked.clear()
        healed = run("healed", "ok\n")
        parents = m.sh(tmp, "git", "rev-list", "--parents", "-1", "origin/healed").stdout.split()
        subject = m.sh(tmp, "git", "log", "-1", "--format=%s", "origin/healed").stdout.strip()
        if asked or not (isinstance(healed, dict) and healed["kind"] == "conflict" and healed["model"] == "none"):
            errs.append(f"a test the base's merge clears read {healed!r} after {len(asked)} model turn(s)")
        elif len(parents) != 3 or subject != "Merge main into this branch and resolve its conflicts":
            errs.append(f"the base's merge landed {subject!r} with {len(parents) - 1} parent(s)")
        harmed = run("harmed", "ok\n")
        if not asked or not isinstance(harmed, m.Missed):
            errs.append(f"a test the base's merge does not clear read {harmed!r} with {len(asked)} model turn(s)")
        # A non-test lane the base's merge clears takes the merge too; one it leaves red goes to the model.
        # Incident: #2697's guardrails failed on advisories main had fixed, and two models were paid to bump the lockfile again.
        for ref, needs in (("advised", "unlocked.txt"), ("wedged", "never.txt")):
            git("checkout", "-q", "-f", "-b", ref, "origin/main"); (tmp / "justfile").write_text("lane name:\n    sh guard.sh\n")
            (tmp / "guard.sh").write_text(f"[ -f {needs} ] || {{ echo 'FAIL check_deny.py'; echo '  --> Cargo.lock:1:1'; exit 1; }}\n")
            git("add", "-A"); git("commit", "-qm", ref); git("push", "-q", "origin", ref)
        git("checkout", "-q", "-f", "main"); (tmp / "unlocked.txt").write_text("x\n"); git("add", "-A"); git("commit", "-qm", "unlock")
        git("push", "-q", "origin", "main"); git("fetch", "-q", "origin")
        asked.clear()
        locked = run("advised", "ok\n", lanes=("guardrails",))
        if asked or not (isinstance(locked, dict) and locked["kind"] == "conflict" and locked["model"] == "none"):
            errs.append(f"a guardrails lane the base's merge clears read {locked!r} after {len(asked)} model turn(s)")
        wedged = run("wedged", "ok\n", lanes=("guardrails",))
        if not asked:
            errs.append(f"a guardrails lane the base's merge leaves red was merged with no model: {wedged!r}")
        # The trial's own answers: a flake, a head holding the base, a conflict, a run that cannot start.
        real_filtered, answers = m.run_filtered, []

        def scripted(cwd, expr):
            answers.append(expr)
            return m.subprocess.CompletedProcess((), script.pop(0))
        vars(m)["run_filtered"] = scripted
        try:
            pair = {("yi", "t::moved")}
            script = [0, 0]
            if m.base_clears(tmp, "main", pair) or answers:
                errs.append(f"a head holding the base ran a trial: {answers}")
            git("checkout", "-q", "-f", "--detach", "origin/harmed")
            script = [0, 0]
            if m.base_clears(tmp, "main", pair) or len(answers) != 1:
                errs.append("a test that passes before the merge was credited to the merge")
            git("checkout", "-q", "-f", "-b", "clashing", "origin/harmed"); (tmp / "fixed.txt").write_text("mine\n")
            git("add", "-A"); git("commit", "-qm", "clash")
            answers.clear()
            script = [1, 0]
            if m.base_clears(tmp, "main", pair) or len(answers) != 1:
                errs.append("a merge that conflicts was credited with clearing the test")
        finally:
            vars(m)["run_filtered"] = real_filtered
        m.TEST_LANE = ["sh", "lane.sh"]
        # A history no fix rewrites is a hand-off before any model is paid.
        text = "FAIL commit_style (50 commits)\n  9a31c18a seed\nFAIL comments (1)\n  x"
        if not m.hopeless(text):
            errs.append(f"a refusal no model can change was sent to one: {text!r}")
        text = "FAIL comments (1)\n  z"
        if m.hopeless(text):
            errs.append(f"a refusal a model can change was handed to a person: {text!r}")
        # A lane this box cannot run is a person's before any model: a head pinning a toolchain the worker may not install.
        git("checkout", "-q", "-f", "-b", "pinned", "origin/topic"); (tmp / "rust-toolchain.toml").write_text('[toolchain]\nchannel = "1.0.0"\n')
        git("add", "-A"); git("commit", "-qm", "pinned"); git("push", "-q", "origin", "pinned"); git("fetch", "-q", "origin")
        asked.clear()
        pinned = run("pinned", "ok\n")
        git("checkout", "-q", "-f", "main")
        if m.unready(tmp, ["test"]):
            errs.append(f"a tree whose toolchain is installed read as lacking it: {m.unready(tmp, ['test'])[:200]}")
        if asked or not (isinstance(pinned, m.Handoff) and "cannot run the test lane(s) over this head" in str(pinned) and "1.0.0" in str(pinned)):
            errs.append(f"a head whose toolchain the worker lacks asked {len(asked)} model turn(s) and read {pinned!r}")
        if "no lane named 'bench'" not in m.unready(tmp, ["test", "bench"]):
            errs.append(f"a lane nobody said the needs of read as runnable: {m.unready(tmp, ['bench'])!r}")
        # The trusted side readies the box before the worker, which may install nothing.
        real_needs, real_worker, reached = m.NEEDS, m.in_worker, []
        (tmp / "broken.sh").write_text("echo 'E: Unable to locate package libxkbcommon-dev'; exit 100\n")
        vars(m).update(NEEDS=tmp / "broken.sh", in_worker=lambda *a: reached.append(a) or {})
        m.LACKS.clear()
        try:
            m.fix({"number": 7, "title": "t", "head": {"sha": head, "ref": "ruled"}, "base": {"ref": "main"}}, root=tmp, kind="gate", lanes=["desktop"])
            errs.append("a gate fix on a runner that cannot be readied went to the worker")
        except m.Unready as err:
            if reached or "Unable to locate package" not in str(err):
                errs.append(f"a runner that cannot be readied reached the worker {len(reached)} time(s) and read {err}")
        except m.Handoff as err:
            errs.append(f"a runner that cannot be readied was ledgered against the head as a hand-off: {err}")
        finally:
            vars(m).update(NEEDS=real_needs, in_worker=real_worker)
            m.LACKS.clear()
        # A fix's turns stop at `ends` and its worker is killed only at `wall`: the commit hook after the last turn needs the time between.
        ends, wall, deadlines, told = m.time.time() + 1000, m.time.time() + 4000, [], []

        def stands_in(work, op, args, deadline, given=None):
            deadlines.append((args["ends"], deadline))
            given.append("steps: setup 0m01s")
            raise m.Handoff("stood in")
        vars(m).update(in_worker=stands_in)
        try:
            m.fix({"number": 7, "title": "t", "head": {"sha": head, "ref": "ruled"}, "base": {"ref": "main"}}, root=tmp, ends=ends, wall=wall, told=told)
        except (m.Handoff, AttributeError):
            pass
        finally:
            vars(m).update(in_worker=real_worker)
        if deadlines != [(ends, wall)] or told != ["steps: setup 0m01s"]:
            errs.append(f"a fix whose turns end at {ends:.0f} and whose pass ends at {wall:.0f} gave its worker {deadlines}, and its caller took the steps {told}")
        # The same evidence at the same tier is bought once: a lane that names a.txt, on a head that already paid for it.
        git("checkout", "-q", "-f", "-b", "again", "origin/main"); (tmp / "a.txt").write_text("bug\n")
        (tmp / "lane.sh").write_text("if grep -q bug a.txt; then echo 'error: a.txt holds a bug'; echo '  --> a.txt:1:1'; exit 1; fi\n")
        git("add", "-A"); git("commit", "-qm", "again"); git("push", "-q", "origin", "again"); git("fetch", "-q", "origin")
        ev, seen_of = m.digest(["a.txt"]), lambda got: getattr(got, "seen", None)
        full = m.TIER_TURNS * len(m.TIERS)
        for law, turns, want, why in (
                ({}, full, {}, "with the stops off"),
                ({"stops": "shadow"}, full, {"ev": ev, "tier": "low"}, "in shadow on a head that bought nothing"),
                ({"stops": "shadow", "paid": [[ev, "low"]]}, full, {"ev": ev, "tier": "low", "shadow": "bought"}, "in shadow on a head that bought it"),
                ({"stops": "on", "paid": [[ev, "low"]]}, 0, {"ev": ev, "tier": "low"}, "on a head that bought it"),
                ({"stops": "on", "paid": [[ev, "low"]], "asked": True}, full, {"ev": ev, "tier": "low"}, "on a person's ask"),
                ({"stops": "on", "paid": [[ev, "high"], [m.digest(["b.txt"]), "low"]]}, full, {"ev": ev, "tier": "low"}, "bought at another tier, or other evidence at this one")):
            asked.clear()
            got = run("again", "bug still\n", ["lint"], **law)
            if len(asked) != turns or seen_of(got) != want or isinstance(got, m.Handoff) != (not turns) or (not turns and "not bought twice" not in str(got)):
                errs.append(f"a failure {why} asked {len(asked)} model turn(s), not {turns}, and read {got!r} carrying {seen_of(got)}")
        asked.clear()
        fresh = run("again", "ok\n", ["lint"], stops="on")
        if not (isinstance(fresh, dict) and fresh.get("ev") == ev and len(asked) == 1):
            errs.append(f"a fix under the stops read {fresh!r} after {len(asked)} turn(s), without its evidence")
        # A refusal that names nothing is recorded as that and still bought, however often: it is not evidence of one failure.
        git("checkout", "-q", "-f", "-b", "nameless", "origin/main")
        (tmp / "lane.sh").write_text("echo \"error: 'cargo-fmt' is not installed for the toolchain '1.97.1-x86_64-unknown-linux-gnu'.\"; exit 1\n")
        git("add", "-A"); git("commit", "-qm", "nameless"); git("push", "-q", "origin", "nameless"); git("fetch", "-q", "origin")
        for law in ({"stops": "shadow"}, {"stops": "on", "paid": [[m.digest([]), "low"]]}):
            asked.clear()
            got = run("nameless", "ok\n", ["lint"], **law)
            if len(asked) != full or seen_of(got) != {"ev": m.digest([]), "tier": "low", "shadow": "unknown"}:
                errs.append(f"a refusal that names nothing under {law} asked {len(asked)} model turn(s), not {full}, and carried {seen_of(got)}")
        # A lockfile the lane rewrote is the host's to commit: no model, the lane's own bytes, and only when it is all the lane
        # rewrote. Off and in shadow it lands as it did before, behind one paid turn that had nothing to write.
        for ref, extra, law, turns, lands in (("locked", "", {"stops": "on"}, 0, True), ("scribbled", "echo touched >> a.txt; ", {"stops": "on"}, full, False),
                                              ("strewn", "echo new > strewn.txt; ", {"stops": "on"}, full, False),
                                              ("unlocked", "", {}, 1, True), ("shadowed", "", {"stops": "shadow"}, 1, True)):
            git("checkout", "-q", "-f", "-b", ref, "origin/main"); (tmp / "Cargo.lock").write_text("old\n"); (tmp / "lock.want").write_text("new\n")
            (tmp / "lane.sh").write_text(f"before=$(git status --porcelain); cp lock.want Cargo.lock; {extra}"
                                         "if [ \"$before\" != \"$(git status --porcelain)\" ]; then echo 'the gate regenerated files — commit them:'; git status --porcelain; exit 1; fi\n")
            git("add", "-A"); git("commit", "-qm", ref); git("push", "-q", "origin", ref); git("fetch", "-q", "origin")
            asked.clear()
            got = run(ref, "ok\n", ["lint"], **law)
            m.sh(tmp, "git", "fetch", "-q", "origin")
            landed = m.sh(tmp, "git", "show", f"origin/{ref}:Cargo.lock").stdout
            if len(asked) != turns or (landed == "new\n") != lands or (not turns and not (isinstance(got, dict) and got["model"] == "none" and "regenerated Cargo.lock" in got["summary"])):
                errs.append(f"a lane that rewrote its lockfile{' and a source file' if extra else ''} under {law or 'the stops off'} asked {len(asked)} model "
                            f"turn(s), not {turns}, landed Cargo.lock {landed!r} and read {got!r}")
        # A head the base's merge clears is merged with its index at HEAD: the lockfile staged a moment ago goes back first.
        git("checkout", "-q", "-f", "-b", "lockbehind", "origin/main"); (tmp / "Cargo.lock").write_text("old\n"); (tmp / "lock.want").write_text("new\n")
        (tmp / "lane.sh").write_text("before=$(git status --porcelain); cp lock.want Cargo.lock; "
                                     "if [ \"$before\" != \"$(git status --porcelain)\" ]; then echo 'the gate regenerated files — commit them:'; git status --porcelain; exit 1; fi\n")
        git("add", "-A"); git("commit", "-qm", "lockbehind"); git("push", "-q", "origin", "lockbehind"); git("fetch", "-q", "origin")
        with m.workspace(tmp, m.sh(tmp, "git", "rev-parse", "origin/lockbehind").stdout.strip()) as work, \
                m.mock.patch.object(m, "base_clears", lambda *a: True):
            try:
                merged = m.gate_in(work / "clone", {"number": 7, "title": "t", "base": {"ref": "flaky"}}, ["lint"], lambda *a: {}, stops="on")
            except RuntimeError as err:
                merged = err
            lock = m.sh(work / "clone", "git", "show", ":Cargo.lock", check=False).stdout
            if not (isinstance(merged, tuple) and merged[3] and (work / "clone/b.txt").exists() and lock == "old\n"):
                errs.append(f"a head whose lockfile the lane rewrote and whose base's merge clears it read {merged!r} with Cargo.lock {lock!r} in the merge")
        # #2532's wall-clock test, the line its lane printed: failing in the lane and passing run alone, it is a flake. Alone on a
        # head it buys no model and reruns the gate; beside a real failure the fix is judged without it.
        clock = ("yi-runtime::integration", "memory_journal::an_append_after_fifty_thousand_records_costs_what_the_first_one_does")
        m.TEST_LANE = ["sh", "clock.sh"]
        script = (
            "if [ \"$1\" = -E ]; then if grep -q bug a.txt && echo \"$2\" | grep -q t::bug; then echo '        FAIL [   0.1s] (1/1) yi t::bug'; exit 1; fi; exit 0; fi\n"
            f"echo '        TRY 1 FAIL [   3.785s] (─────────) {' '.join(clock)}'; echo \"    thread '{clock[1]}' panicked at crates/runtime/tests/memory_journal.rs:76:5:\"; "
            "echo '    a read at 50,000 records took 5.011052ms, at 1,000 1.262605ms'; if grep -q bug a.txt; then echo '        FAIL [   0.1s] (2/2) yi t::bug'; "
            "echo \"    thread 't::bug' panicked at a.rs:1:5:\"; echo '    a.txt holds a bug'; fi; exit 1\n")
        for ref, text in (("clocked", "ok\n"), ("clockbug", "bug\n")):
            git("checkout", "-q", "-f", "-b", ref, "origin/main"); (tmp / "a.txt").write_text(text); (tmp / "clock.sh").write_text(script)
            git("add", "-A"); git("commit", "-qm", ref)
            git("push", "-q", "origin", ref)
        git("fetch", "-q", "origin")
        # Passing alone is no evidence by itself: a suite-order bug the PR brings does too. Only a known flake from another PR, or
        # one failing a lone run at the base, is rerun, and once per PR.
        for law, flake, why in (({}, False, "with no evidence"), ({"known": [clock]}, True, "known from another PR"),
                                ({"known": [clock], "reran": [m.digest(list(clock))]}, False, "known, but rerun once on this PR already")):
            asked.clear()
            alone = run("clocked", "ok\n", **law)
            if bool(asked) == flake or isinstance(alone, m.Flaky) != flake or flake and alone.tests != {clock} \
                    or not flake and "shared state or ordering" not in (asked or [""])[0]:
                errs.append(f"a test that fails in its lane and passes alone, {why}, asked {len(asked)} model turn(s) and read {alone!r}")
        asked.clear()
        beside = run("clockbug", "ok\n", known=[clock])
        if len(asked) != 1 or not (isinstance(beside, dict) and [tuple(t) for t in beside["flaked"]] == [clock] and "passed when run again" in beside["summary"]):
            errs.append(f"a fix whose lane still fails only a flake read {beside!r} after {len(asked)} turn(s)")
        # #2449's lane outran its limit three passes running: the runner's time, said as such, with no model and no miss.
        m.TEST_LANE = ["sh", "lane.sh"]
        git("checkout", "-q", "-f", "-b", "slow", "origin/main"); (tmp / "lane.sh").write_text("sleep 3\n")
        git("add", "-A"); git("commit", "-qm", "slow"); git("push", "-q", "origin", "slow"); git("fetch", "-q", "origin")
        asked.clear()
        with m.mock.patch.dict(m.LANE_LIMITS, {"lint": 1}):
            slow = run("slow", "ok\n", ["lint"])
        row = {"user": {"login": m.pr_review.BOT}, "created_at": m.ISO(m.time.time()), "body": m.render(7, {"kind": "gate", "from": "a", "stop": "slow"}, "slow", str(slow))}
        if asked or not isinstance(slow, m.Slow) or "`just lane lint` did not finish in the 1 seconds" not in str(slow) or m.misses([row, row]):
            errs.append(f"a lane past its limit asked {len(asked)} model turn(s), read {slow!r} and counted {m.misses([row, row])} miss(es)")
        late = m.Slow("the fixer's worker (fix) was still running 2759 s in, past its pass's end, so it and its processes were killed")
        if m.slow_fields("gate", "a" * 40, slow)["lanes"] != "lint" or m.slow_fields("findings", "a" * 40, late) != \
                {"kind": "findings", "from": "a" * 12, "stop": "slow", "lanes": "worker"}:
            errs.append(f"a slow row read {m.slow_fields('findings', 'a' * 40, late)}, not a findings fix's own kind past its time")
        # A worker killed mid-turn shows its last lines, so the turn's line is written before the model runs, not after.
        said, held = m.io.StringIO(), []
        with m.mock.patch.object(m.sys, "stderr", said):
            m.turned(lambda *a: held.append(said.getvalue()) or {}, "fix it", ("openrouter/x/model", "low"))
        if not held or "model turn 1 starts on openrouter/x/model" not in held[0]:
            errs.append(f"a model turn began with {held!r} on the worker's stderr, so a kill during it names no step")
        # A lane that outran its limit after a paid fix runs once more: a second run that finishes pushes the fix, one more
        # timeout is `slow`, and no patch rides any comment.
        mark = tmp.parent / (tmp.name + "-timed")
        for ref, sleep, want in (("timed", f"if [ ! -f {mark} ]; then : > {mark}; sleep 3; fi", dict), ("timedout", "sleep 3", m.Slow)):
            git("checkout", "-q", "-f", "-b", ref, "origin/main"); (tmp / "a.txt").write_text("bug\n")
            (tmp / "lane.sh").write_text(f"if grep -q bug a.txt; then echo 'error: a.txt holds a bug'; echo '  --> a.txt:1:1'; exit 1; fi; {sleep}\n")
            git("add", "-A"); git("commit", "-qm", ref); git("push", "-q", "origin", ref); git("fetch", "-q", "origin")
            asked.clear()
            with m.mock.patch.dict(m.LANE_LIMITS, {"lint": 1}):
                got = run(ref, "ok\n", ["lint"])
            if len(asked) != 1 or not isinstance(got, want) or want is m.Slow and "diff" in str(got):
                errs.append(f"a paid fix whose lane outran its limit {'once' if want is dict else 'twice'} asked {len(asked)} turn(s) and read {got!r}")
        mark.unlink(missing_ok=True)
        # A flake probe is one lone run at the base: given the test's lane time three times over, it reads a run past that
        # as undetermined, never slow, so the test stays the PR's; past two suspects or the attempt's time, none runs.
        module, got = m, []
        m.TEST_LANE = ["sh", "-c", "sleep 3"]
        with m.mock.patch.object(module, "PROBE_SECS", (1, 1)):
            try:
                hung = m.probed(tmp, "main", ("yi", "t::x"), "", {}, None)
            except m.subprocess.TimeoutExpired as err:
                hung = err
        # The base builds before the probe's clock starts: a two-second build under a one-second probe still reads the flake.
        m.TEST_LANE = ["sh", "-c", "if [ ! -f built ]; then sleep 2; : > built; fi; case \"$*\" in *--no-run*) exit 0;; esac; "
                     "echo '        FAIL [   0.1s] (1/1) yi t::x'; exit 1", "lane"]
        with m.mock.patch.object(module, "PROBE_SECS", (1, 1)):
            built = m.probed(tmp, "main", ("yi", "t::x"), "", {}, None)
        with m.mock.patch.object(module, "flaky_at_base", lambda clone, base_ref, test, secs: got.append(secs) or True):
            flakes, row = {}, "        FAIL [  20.0s] (1/1) yi t::x"
            ran = [m.probed(tmp, "main", ("yi", "t::x"), row, flakes, None) for _ in range(3)]
            late = m.probed(tmp, "main", ("yi", "t::x"), row, {}, m.time.time() + 10)
        if hung is not False or not built or ran != [True, True, False] or got != [60.0, 60.0] or late:
            errs.append(f"flake probes read {hung!r} past their time, {built} after a slow build, {ran} for three suspects with times {got}, "
                        f"and {late} with 10 s left")
        with m.without_env("TMPDIR"):
            m.os.environ["TMPDIR"] = str(tmp / ".." / "autofix-tmp")
            if ".." in m.pathlib.Path(m.scrubbed()["TMPDIR"]).parts:
                errs.append(f"a dotted TMPDIR reached the PR's code as {m.scrubbed()['TMPDIR']}")
    finally:
        m.TEST_LANE = saved
        m.os.environ["PATH"] = path
        m.shutil.rmtree(bins, ignore_errors=True)
        m.shutil.rmtree(tmp, ignore_errors=True)
        m.shutil.rmtree(bare, ignore_errors=True)
    return errs


def tier_selfcheck(m):
    errs = [f"the split's {name} condition disabled and every case still passes" for name in ("small", "raised", "switch", "held") if not m.split_cases(name)]
    errs += m.split_cases()
    # Off means off: with FIXER_TIER_SPLIT unset every findings fix takes main's tier, its streak and floor included.
    with m.mock.patch.dict(m.os.environ):
        m.os.environ.pop("FIXER_TIER_SPLIT", None)
        split = m.split_mode() == "on"
    for highs, mediums, files, tried, streak, floor in m.itertools.product(range(4), range(9), range(1, 5), range(3), range(4), range(3)):
        todo = [{"severity": "high" if i < highs else "medium", "path": f"{i % files}.rs", "since": i % 2} for i in range(highs + mediums)]
        if m.findings_tier(todo, tried, streak, floor, split, 7, 2)[0] != m.tier_for(m.points(highs, mediums), tried + streak, floor):
            errs.append(f"with the split unset, {highs} high(s), {mediums} medium(s) on {files} file(s), tried {tried}, streak {streak} "
                        f"and floor {floor} left main's tier")
            break
    for told, want in (("on", "on"), ("off", "off"), ("", "off"), ("yes", "off")):
        with m.mock.patch.dict(m.os.environ, {"FIXER_TIER_SPLIT": told}), m.contextlib.redirect_stdout(m.io.StringIO()) as out:
            if m.split_mode() != want or (told == "yes") != ("FIXER_TIER_SPLIT" in out.getvalue()):
                errs.append(f"FIXER_TIER_SPLIT={told!r} read {m.split_mode()!r}, not {want!r}, or went unsaid")
    prs = m.json.loads((m.OUTAGE / "comments.json").read_text())["prs"]
    # Stand-ins for verdicts the record has none of under the split: a miss and a failure on the points arm.
    lost = [{"user": {"login": m.pr_review.BOT}, "created_at": "2026-11-15T09:00:00Z", "body": m.render(2250, {"kind": "findings", "from": "3327dc4b51e9",
             "round": 3, "arm": "points", "tier": "low"}, verdict, "s", meter=m.mock.Mock(fields=lambda: {"cost": "0.0500"}))} for verdict in ("missed", "failed")]
    with m.mock.patch.dict(m.os.environ, {"YI_ROUND_AUTHORS": "yi-bot,jack"}):
        got = [m.arm_outcomes(prs["2238"]), m.arm_outcomes(prs["2250"] + lost)]
    if got != [{"floor": {"attempts": 1, "dollars": 1.8113, "clean": 1}},
               {"floor": {"attempts": 1, "dollars": 1.045, "clean": 1}, "points": {"attempts": 2, "dollars": 0.1, "clean": 0}}]:
        errs.append(f"the recorded arms of #2238 and #2250 and two lost attempts counted {got}")
    for model, room, refused in ((m.TIERS[2], m.PRICE["high"], True), (m.TIERS[2], m.PRICE["high"] + 0.01, False), (m.TIERS[0], m.PRICE["high"], False)):
        try:
            m.charge({"PR": room, "day": 99.0}, model)
            got = False
        except m.Capped:
            got = True
        if got != refused:
            errs.append(f"a {model[0]} call with ${room:.2f} left under the cap was {'refused' if got else 'let through'}")
    asked, rooms = [], {"PR": m.PRICE["low"] + 0.01}
    answer = m.asker(lambda *a, **k: asked.append(k["model"]) or {}, m.ROOT, m.ROOT, m.bot_meter.Meter(), rooms)
    answer("p", m.TIERS[0]), answer("p", m.TIERS[0])
    for call in (lambda: answer("p", m.TIERS[2]), lambda: m.asker(lambda *a, **k: asked.append(k["model"]) or {}, m.ROOT, m.ROOT, m.bot_meter.Meter(), rooms)("p", m.TIERS[2])):
        try:
            call()
        except m.Capped:
            asked.append("capped")
    if asked != [m.TIERS[0][0], m.TIERS[0][0], "capped", "capped"]:
        errs.append(f"an attempt's model calls under a cap ran {asked}: a tier's first call is priced, a climb's too, its later turns not")
    # Every turn is priced before it starts at its tier's price plus what the attempt's turns really cost: three $1 turns
    # under a $2.20 room stop before the third, and nine turns each costing their tier's price, the worst the ladder pays,
    # fit the PR cap and spend exactly 3 x (low + medium + high).
    for room, costs, want in ((2.20, [m.TIERS[0]] * 3, 2), (m.CAP_PR, [t for t in m.TIERS for _ in range(m.TIER_TURNS)], 9)):
        meter, ran = m.bot_meter.Meter(), []
        answer = m.asker(lambda *a, **k: ran.append(k["model"]) or setattr(k["meter"], "cost", k["meter"].cost + (
            1.0 if room < 3 else m.PRICE[m.TIER_NAMES[[m for m, _ in m.TIERS].index(k["model"])]])) or {}, m.ROOT, m.ROOT, meter, {"PR": room, "day": m.CAP_DAY})
        try:
            for model in costs:
                answer("p", model)
        except m.Capped:
            pass
        if len(ran) != want or want == 9 and round(meter.cost, 2) != round(3 * sum(m.PRICE.values()), 2):
            errs.append(f"turns under a ${room:.2f} room ran {len(ran)}, not {want}, and spent ${meter.cost:.2f}")
    # Each turn carries its tier's token limit, and a turn stopped at it is a finished turn whose edits the checks judge.
    flags = []

    def leased(*a, **k):
        flags.append(k.get("flags"))
        raise m.forge.Unanswered(f"yi ask exited 4: error: it spent its {m.TURN_TOKENS['high']} {m.SPENT_LIMIT}: no tool call runs")
    said = m.asker(leased, m.ROOT, m.ROOT, m.bot_meter.Meter(), None)("p", m.TIERS[2])
    if flags != [("--tokens", str(m.TURN_TOKENS["high"]))] or "token limit" not in said.get("summary", ""):
        errs.append(f"a top-tier turn ran with {flags} and its spent limit read {said!r}")
    # A late start keeps its place until an attempt writes a newer row; a capped row that pushed is a push, so misses reset.
    row = lambda n, verdict, ago, **f: {"user": {"login": m.pr_review.BOT}, "created_at": m.ISO(m.time.time() - ago),
                                         "body": m.render(n, {"kind": "gate", "from": "a" * 12, **f}, verdict, "r")}
    rows = m.autofix_rows([row(1, "deferred", 9000, stop="late"), row(2, "deferred", 9000, stop="late"), row(2, "pushed", 60, to="b" * 12, files=1,
                                                                                                         model="m", tier="low", summary="s")])
    if m.late_starts(rows) != {"1"}:
        errs.append(f"late starts read {m.late_starts(rows)}, not #1 alone, whose late row is its newest after two passes")
    if m.misses([row(1, "missed", 600), row(1, "capped", 60, to="b" * 12, price="0.25")]):
        errs.append("a capped row that pushed what it finished did not reset the misses before it")
    errs += m.conflict_price_selfcheck()
    if "arm=floor" not in m.render(1, {"kind": "findings", "from": "a", "to": "b", "files": 1, "model": "m", "tier": "medium", "round": 2,
                                     "summary": "s", "arm": "floor"}, "pushed"):
        errs.append("an attempt's arm is not on its comment's meta line, so no count can read it")
    return errs


def silent_selfcheck(m):
    """The paths that ended silent or crashed: a hung worker, a refused Ratchet, a refused description edit, a lost ledger
    row and one PR's exception in a pass. Every forge call meets a stand-in and every wait is patched out."""
    errs, module, tmp = [], m, m.pathlib.Path(m.tempfile.mkdtemp(prefix="yi-autofix-silent-"))
    git = lambda *a: m.sh(tmp / "repo", "git", "-c", "user.name=t", "-c", "user.email=t@t", *a)
    try:
        (tmp / "repo").mkdir()
        git("init", "-q", "-b", "main"); (tmp / "repo/a.txt").write_text("a\n"); git("add", "-A"); git("commit", "-qm", "main")
        # A worker that never answers is killed with its process group at its deadline, and the pass is told what hung. The
        # stand-in worker is a shell, so no Python process here ever meets the kill.
        bins = tmp / "bin"
        bins.mkdir()
        (bins / "worker").write_text(f"#!/bin/sh\necho $$ > {tmp}/hung.pid\necho 'compiling the world'\nexec sleep 30\n")
        (bins / "worker").chmod(0o755)
        # Incident: as root the worker runs as another user, who could not reach this stub in a root-only temp dir, nor
        # write its pid; and as root it starts the interpreter worker_python picks, while PYTHON runs the kill after it.
        tmp.chmod(0o1777)
        stub = (m.mock.patch.object(module, "worker_python", lambda _: (str(bins / "worker"), {})) if not m.os.geteuid()
                else m.mock.patch.object(module, "PYTHON", str(bins / "worker")))
        # Incident: as root the box copied the job's whole cargo target, cargo home and yi home into /tmp and filled the runner's disk.
        bare = {"HOME": str(tmp / "home"), "CARGO_HOME": str(tmp / "cargo-home"), "CARGO_TARGET_DIR": str(tmp / "target")}
        with stub, m.mock.patch.dict(m.os.environ, bare), m.mock.patch.object(module, "WORKER_GRACE", 3), \
                m.workspace(tmp / "repo", git("rev-parse", "HEAD").stdout.strip()) as work:
            started = m.time.monotonic()
            try:
                got = m.in_worker(work, "filter", {"expr": "test(=x)"}, m.time.time())
            except RuntimeError as err:
                got = err
        pid = int((tmp / "hung.pid").read_text()) if (tmp / "hung.pid").is_file() else 0
        alive = bool(pid) and m.subprocess.run(["kill", "-0", str(pid)], capture_output=True).returncode == 0
        if not isinstance(got, m.Slow) or alive or m.time.monotonic() - started > 20 or "(filter)" not in str(got):
            errs.append(f"a hung worker read {got!r} after {m.time.monotonic() - started:.0f} s, its child alive={alive}")
        # However the worker ends, by its reply, a raised reply or a kill, the caller takes the steps its two marks make.
        told = {}
        for end, tail in (("replied", "echo '{\"value\": 1}'"), ("raised", "echo '{\"raised\": \"Handoff\", \"args\": [\"x\"]}'"), ("killed", "exec sleep 30")):
            (bins / end).write_text(f"#!/bin/sh\necho '10:00:00 autofix: lanes test start' >&2\necho '10:00:01 autofix: the commit starts' >&2\n{tail}\n")
            (bins / end).chmod(0o755)
            stub = (m.mock.patch.object(module, "worker_python", lambda _, end=end: (str(bins / end), {})) if not m.os.geteuid()
                    else m.mock.patch.object(module, "PYTHON", str(bins / end)))
            with stub, m.mock.patch.dict(m.os.environ, bare), m.mock.patch.object(module, "WORKER_GRACE", 3), \
                    m.workspace(tmp / "repo", git("rev-parse", "HEAD").stdout.strip()) as work, m.contextlib.suppress(RuntimeError):
                told[end] = []
                m.in_worker(work, "filter", {"expr": "test(=x)"}, m.time.time() + (0 if end == "killed" else 60), told[end])
        if [len(t) == 1 and t[0].startswith("steps: setup ") and " · lanes test 0m01s · commit " in t[0] for t in told.values()] != [True] * 3:
            errs.append(f"a worker's steps did not reach its caller on every end: {told}")
        # A Ratchet commit the hook refuses is left out by rule and said: the fix's own commit is pushed, never a model's baseline.
        repo = tmp / "repo"
        (repo / "scripts/hooks").mkdir(parents=True)
        (repo / "scripts/hooks/pre-commit").write_text("#!/bin/sh\nif git diff --cached --name-only | grep -q baselines; then echo 'FAIL ratchet'; "
                                                       "echo '  baselines ride a commit of their own'; exit 1; fi\n")
        (repo / "scripts/hooks/pre-commit").chmod(0o755)
        (repo / "scripts/guardrails").mkdir(parents=True)
        (repo / "scripts/guardrails/check_request_budget.py").write_text(
            "import json, pathlib\nout = pathlib.Path('scripts/guardrails/baselines')\nout.mkdir(exist_ok=True)\n"
            "(out / 'request_budget.json').write_text(json.dumps({'total': len(pathlib.Path('a.txt').read_text())}))\n")
        (repo / "scripts/guardrails/baselines").mkdir()
        (repo / "scripts/guardrails/baselines/request_budget.json").write_text(m.merge_baseline.layout({"total": 2}))
        git("add", "-A"); git("commit", "-qnm", "hook")
        m.sh(tmp, "git", "init", "-q", "--bare", str(tmp / "remote.git")); git("remote", "add", "origin", str(tmp / "remote.git"))
        git("push", "-q", "origin", "main", "main:topic"); git("fetch", "-q", "origin")
        rnd = {"n": 2, "verdict": "blocked", "findings": [{"lens": "correctness", "severity": "high", "claim": "a is short", "path": "a.txt", "line": 1}]}
        head = git("rev-parse", "origin/topic").stdout.strip()
        try:
            fields = m.fix({"number": 7, "title": "t", "head": {"sha": head, "ref": "topic"}, "base": {"ref": "main"}}, root=repo, kind="findings", rnd=rnd,
                         ask=lambda prompt, schema, cwd, **_: [(m.pathlib.Path(cwd) / "a.txt").write_text("a longer a\n"), {"summary": "longer", "declined": []}][1])
        except RuntimeError as err:
            fields = {"raised": str(err)}
        git("fetch", "-q", "origin")
        landed = git("show", "origin/topic:a.txt").stdout
        baseline = git("show", "origin/topic:scripts/guardrails/baselines/request_budget.json").stdout
        if landed != "a longer a\n" or baseline != m.merge_baseline.layout({"total": 2}) or "left out" not in fields.get("summary", ""):
            errs.append(f"a refused Ratchet read {fields} and landed a.txt={landed!r}, baseline {baseline!r}")
        # A description edit the forge refuses is said, never raised; a 5xx is tried again and then takes.
        answers = []
        api = lambda method, path, payload=None, timeout=None: answers.pop(0)
        with m.mock.patch.object(m.forge_pr, "fgj_api", api), m.mock.patch.object(m.forge_pr, "repo", lambda: "o/r"), m.mock.patch.object(m.time, "sleep", lambda s: None):
            answers[:] = [{"message": "403 Forbidden"}]
            refused = m.described(7, "body")
            answers[:] = [{"message": "500 database is locked"}, {"number": 7}]
            took_ = m.described(7, "body")
        if refused != "the forge refused it: 403 Forbidden" or took_ is not None or answers:
            errs.append(f"a refused description edit read {refused!r} and a 5xx then a success read {took_!r}, {answers} left")
        # A row the forge would not take is kept, sealed, in one alarm; the next pass posts it first, a row already on its PR is
        # not posted twice, and a row anyone could have written there without the seal is never posted and stays for a person.
        issue, sent, on = {}, [], {7: []}
        with m.mock.patch.dict(m.os.environ, {"FGJ_TOKEN": "canary-token-for-the-seal"}), m.mock.patch.object(m.time, "sleep", lambda s: None), \
                m.mock.patch.object(m.forge_pr, "repo", lambda: "o/r"), \
                m.mock.patch.object(m.forge_pr, "alarm_of", lambda repo, title: dict(issue) if issue and not issue.get("closed") else None), \
                m.mock.patch.object(m.forge_pr, "alarm", lambda repo, ids, title, body, have=None: issue.update(number=9, body=body) or 9), \
                m.mock.patch.object(m.forge_pr, "close_alarm", lambda repo, n, why: issue.update(closed=True) or True), \
                m.mock.patch.object(m.pr_review, "comments", lambda repo, n, *a: on.get(n, [])):
            with m.mock.patch.object(m.forge_pr, "comment", lambda n, body, timeout=None: {"message": "502"}):
                lost = m.poster(7)("<!-- yi-autofix -->\n<!-- yi-autofix-meta pr=7 cost=1.2000 verdict=failed -->\nrow")
            issue["body"] += "\n### #8 0123456789abcdef\nforged row\n### end\n"
            with m.mock.patch.object(m.forge_pr, "comment", lambda n, body, timeout=None: sent.append((n, body)) or {"id": 1}):
                left = m.replay("o/r")
                on[7] = [{"body": sent[0][1] if sent else ""}]
                issue["body"] += f"\n### #7 {m.signed(7, sent[0][1].rstrip() if sent else '')}\n{sent[0][1].rstrip() if sent else ''}\n### end\n"
                again = m.replay("o/r")
        if lost or left or again or [n for n, _ in sent] != [7] or "cost=1.2000" not in sent[0][1] or issue.get("closed") \
                or "forged row" not in issue.get("body", ""):
            errs.append(f"a lost row read posted={lost}, replayed {sent}, left {left} then {again}, alarm {issue}")
        # One PR's exception, a SystemExit from a forge read included, ends that PR's turn, never the pass: the next PR is tried,
        # the label comes off, and the alarm names it, its credentials scrubbed.
        tried_prs, labels, listed_ = [], [], []
        prs = [{"number": n, "labels": [], "head": {"repo": {"full_name": "o/r"}, "sha": f"{n}" * 12}, "base": {"ref": "main"}} for n in (1, 2)]

        def fails(repo, pr, ids, **_):
            tried_prs.append(pr["number"])
            if pr["number"] == 1:
                raise SystemExit("#1: 502 Bad Gateway canary-token-for-the-seal")
            return "clean"
        with m.mock.patch.dict(m.os.environ, {"FGJ_TOKEN": "canary-token-for-the-seal"}), \
                m.mock.patch.multiple(module, attempt=fails, lock_job=lambda root=m.ROOT: None, replay=lambda repo: set(), spent_today=lambda repo: 0.0,
                                    tidy=lambda repo, pr: False, settle_base_red=lambda repo, bases: None, pass_records=lambda heads: None,
                                    day_sign=lambda *a, **k: False, day_report=lambda repo: None, yi_built=lambda repo, ids: True,
                                    alarm_row=lambda repo, ids, title, row, about: listed_.append(row)), \
                m.mock.patch.multiple(m.forge_pr, repo=lambda: "o/r", label_ids=lambda repo, made=None: {}, open_pulls=lambda *a: prs,
                                    alarm_of=lambda *a, **k: None, alarms=lambda *a, **k: [], fgj_api=lambda *a, **k: {"id": 1},
                                    set_label=lambda repo, n, ids, name, on: labels.append((n, name, on)) or True), \
                m.mock.patch.object(m.bot_meter, "since", lambda *a, **k: []), m.mock.patch.object(m.pr_queue, "heartbeat", lambda *a: None), \
                m.mock.patch.object(m.sys, "stdout", m.io.TextIOWrapper(m.io.BytesIO())) as said:
            code = m.cmd_autofix(m.argparse.Namespace(number=None))
            said.flush()
            printed = said.buffer.getvalue().decode()
        if code or tried_prs != [1, 2] or (1, "autofix:working", False) not in labels or not listed_ or any("canary" in x for x in [printed, *listed_]):
            errs.append(f"a pass whose first PR raised SystemExit exited {code}, tried {tried_prs}, labels {labels}, alarm rows {listed_}")
    finally:
        m.shutil.rmtree(tmp, ignore_errors=True)
    return errs


def outage_flow_selfcheck(m):
    """attempt() over recorded outages: no model, no quiet wait, one comment, one act per head, written before it."""
    errs, module, when = [], m, m.pr_review.when
    posted, reruns, calls, issues, notes = [], [], [], [], []
    forge = {"base": "success", "files": [], "statuses": {}, "events": [], "refuse": set(), "queue": "off", "tip": ""}

    def api(method, path, payload=None, timeout=None):
        if method == "POST" and path.endswith("/comments"):
            if "comment" in forge["refuse"]:
                return {"message": "500 database is locked"}
            posted.append(payload["body"])
            return {"id": len(posted)}
        if method == "POST" and path.endswith("/issues"):
            issues.append(dict(payload, number=50 + len(issues), user={"login": m.pr_review.BOT}))
            return issues[-1]
        if method == "PATCH" and (hit := m.re.search(r"/issues/(\d+)$", path)):
            next(i for i in issues if i["number"] == int(hit.group(1))).update(payload)
        if method == "GET" and "/issues?" in path:
            page = int(m.re.search(r"page=(\d+)", path).group(1))
            return [i for i in issues if i.get("state") != "closed"][50 * (page - 1):50 * page]
        if method == "GET" and path.endswith("/actions/variables/MERGE_QUEUE"):
            return {"data": forge["queue"]}
        if method == "POST" and (hit := m.re.search(r"/statuses/(\w+)$", path)):
            forge["statuses"].setdefault(hit.group(1), []).insert(0, payload)
            return payload
        if method == "GET" and (hit := m.re.search(r"/commits/(\w+)/status$", path)):
            if hit.group(1) == "c0" and forge["base"] == "timeout":
                raise m.subprocess.TimeoutExpired("fgj", timeout)
            if hit.group(1) != "c0":
                return {"statuses": forge["statuses"].get(hit.group(1), [])}
            state, said = {"failure": ("failure", "Failing after 9m"), "cancelled": ("failure", "Has been cancelled")}.get(forge["base"], ("success", "Successful in 9m"))
            return {"statuses": [{"context": f"postmerge / warm ({lane}) (push)", "status": state, "description": said} for lane in m.LANES]}
        if method == "GET" and "/files?" in path:
            if forge["files"] is None:
                raise m.subprocess.TimeoutExpired("fgj", m.pr_queue.FORGE_SECS)
            return forge["files"] if "page=1" in path else []
        if method == "GET" and "/timeline?" in path:
            return forge["events"] if "page=1" in path else []
        return []

    def fixing(pr, **kw):
        # A stand-in attempt: a model call, which the caps price, unless the attempt is the host's alone.
        kw["meter"].cost += forge.get("paid", 0.0)
        if not forge.get("free"):
            m.charge(kw["rooms"], m.TIERS[0])
        calls.append(kw["kind"])
        raise m.Handoff("the stand-in model")
    stub = ((m.forge_pr, "git"), (m.forge_pr, "fgj_api"), (m.forge_pr, "cmd_rerun"), (m.forge_pr, "rerun_waits"), (m.forge_pr, "repo"), (m.pr_review, "comments"),
            (m.pr_review, "authors"), (m.bot_meter, "since"), (m.pr_review, "rounds_of"), (module, "conflicts"), (m.forge_pr, "set_label"), (module, "quiet_for"),
            (module, "red_lanes"), (module, "fix"), (module, "stale_lane"), (m.forge_pr, "ancestor"))
    saved = [getattr(mod, name) for mod, name in stub]
    sweep, own = m.recorded("kill-11-24", "2026-11-24T12:55:00Z"), m.recorded("own-11-14", "2026-11-14T10:47:00Z")
    after = m.recorded("kill-11-24", "2026-11-24T13:40:00Z")
    seen = lambda found: {"records": found[0], "heads": found[1], "bases": {}, "issues": {}}
    head = next(s for s in sweep[1] if s.startswith("bfe679dd"))
    pr = {"number": 2329, "title": "t", "state": "open", "labels": [], "head": {"sha": head, "repo": {"full_name": "o/r"}}, "base": {"ref": "main"}}
    quiet, AREA = {"for": 0}, {"area:forge-ci": 9}
    labelled = lambda pr, *names: dict(pr, labels=[{"name": n} for n in names])
    pass_attempt = lambda pr, found, day=0.0, asked=False: m.attempt("o/r", pr, AREA, asked, found and seen(found), day)
    row = lambda at=None: {"user": {"login": m.pr_review.BOT}, "created_at": at or m.ISO(m.time.time() - 60), "body": posted[-1]}
    try:
        m.forge_pr.git, m.forge_pr.fgj_api, m.forge_pr.repo = (lambda *a, **k: {"rev-list": "c0", "rev-parse": forge["tip"]}.get(a[0], "")), api, (lambda: "o/r")
        m.forge_pr.cmd_rerun, m.forge_pr.rerun_waits = (lambda ns: reruns.append(ns.number)), (lambda pr: [])
        m.pr_review.comments, m.pr_review.authors, m.bot_meter.since = (lambda repo, n, *a: notes), (lambda: {"jack"}), (lambda *a: [])
        m.pr_review.rounds_of, module.conflicts, module.quiet_for = (lambda *a: []), (lambda pr, push=False: []), (lambda *a: quiet["for"])
        m.forge_pr.set_label, module.red_lanes, module.fix = (lambda *a: True), (lambda repo, sha: ["guardrails", "lint", "test"]), fixing
        module.stale_lane = lambda *a: False
        # Every head here holds main, so no pass merges it in.
        m.forge_pr.ancestor = lambda *a: True
        said = pass_attempt(pr, sweep)
        if said != "shared" or calls or reruns or len(posted) != 1 or "verdict=shared" not in posted[0] or "4 other job(s)" not in posted[0]:
            errs.append(f"a red the rollback's sweep made read {said}, model {calls}, reruns {reruns}: {posted[-1:]}")
            return errs
        notes[:] = [row()]
        if pass_attempt(pr, sweep) != "waiting" or len(posted) != 1 or calls:
            errs.append("a shared red said so twice, or paid a model, while the lane was still red elsewhere")
        forge["refuse"].add("comment")
        with m.mock.patch.object(m.time, "sleep", lambda secs: None):
            if pass_attempt(pr, after) != "waiting" or reruns:
                errs.append(f"a rerun whose comment the forge refused still reran: {reruns}")
        forge["refuse"].clear()
        # A refused rerun row stood for no rerun, so it is not kept to be posted later as one.
        if any(i.get("title") == m.LOST_TITLE for i in issues):
            errs.append(f"a refused rerun row was kept for a later pass: {issues}")
        if pass_attempt(pr, after) != "rerun" or reruns != ["2329"] or "verdict=rerun" not in posted[-1]:
            errs.append(f"a shared red was not rerun once the lane ran green elsewhere: reruns {reruns}, {posted[-1][:120]!r}")
        notes.append(row())
        if pass_attempt(pr, after) != "wait" or reruns != ["2329"]:
            errs.append("a shared red reran a second time, past the head's one rerun")
        notes[:], count = [], len(posted)
        for labels, want in ((("autofix:failed",), "stopped"), (("autofix:hold",), "hold")):
            if pass_attempt(labelled(pr, *labels), sweep) != want or len(posted) != count or reruns != ["2329"]:
                errs.append(f"a PR labelled {labels} met the shared-red wait: {posted[count:]}")
        # A person's `autofix` label, like `just pr autofix N`, asks for a try past the outage.
        for asked, labels in ((False, ("autofix",)), (True, ())):
            calls[:], count = [], len(posted)
            pass_attempt(labelled(pr, *labels), sweep, asked=asked)
            if calls != ["gate"]:
                errs.append(f"a PR asked by {'the verb' if asked else 'its label'} waited on the outage instead: model {calls}, {posted[count:]}")
        # A red lane no record shows yet (desktop here) beside swept ones is not yet known to be shared.
        module.red_lanes, count = (lambda repo, sha: ["desktop", "guardrails", "lint", "test"]), len(posted)
        if pass_attempt(pr, sweep) != "wait" or len(posted) != count:
            errs.append(f"a red lane with no record beside swept ones took the no-model path: {posted[count:]}")
        module.red_lanes = lambda repo, sha: ["guardrails", "lint", "test"]
        calls[:] = []
        for found, why in ((None, "records the forge did not list"), (own, "a lone red")):
            count = len(posted)
            pr2 = dict(pr, number=2236, head=dict(pr["head"], sha=next(s for s in own[1] if s.startswith("0c78ce91"))))
            if pass_attempt(pr2 if found else pr, found) != "wait" or len(posted) != count:
                errs.append(f"{why} did not keep today's quiet wait")
        # #1429 on 10-23: lint and guardrails red in main's burst, its test lane its own.
        mixed = m.recorded("mixed-10-23", "2026-10-23T17:04:05Z")
        pr3 = dict(pr, number=1429, head=dict(pr["head"], sha=next(s for s in mixed[1] if s.startswith("95211b5c"))))
        count = len(posted)
        if pass_attempt(pr3, mixed) != "wait" or len(posted) != count:
            errs.append(f"a head with one lane of its own beside shared ones took the no-model path: {posted[count:]}")
        notes[:] = [{"user": {"login": m.pr_review.BOT}, "created_at": m.ISO(m.time.time() - 60), "body": "<!-- yi-autofix -->\n<!-- yi-autofix-meta "
                     f"pr=1429 kind=gate from={pr3['head']['sha'][:12]} lanes=guardrails:burst,lint:burst verdict=shared -->\n"}]
        if pass_attempt(pr3, mixed) != "wait" or len(posted) != count:
            errs.append("a lane of the head's own went red after its comment called the others shared, and still waited on the outage")
        # #2003 on 11-03: past six hours #2002's red leaves the listing, so the burst no longer shows; the head's comment
        # keeps the lane shared, no model is paid, and the head reruns once the lane runs green elsewhere, at 19:16.
        burst, gone, back = (m.recorded("told-11-03", at) for at in ("2026-11-03T08:19:04Z", "2026-11-03T08:34:04Z", "2026-11-03T19:30:00Z"))
        pr4 = dict(pr, number=2003, head=dict(pr["head"], sha=next(s for s in burst[1] if s.startswith("c8f3bc66"))))
        module.red_lanes, notes[:], calls[:] = (lambda repo, sha: ["guardrails"]), [], []
        said = pass_attempt(pr4, burst)
        if said != "shared" or "lanes=guardrails:burst" not in posted[-1] or "#1733, #2002 and on main" not in posted[-1] or "merged in" not in posted[-1]:
            errs.append(f"#2003's burst read {said}: {posted[-1][-300:]!r}")
        notes[:] = [row("2026-11-03T08:19:30Z")]
        if pass_attempt(pr4, gone) != "waiting" or calls or reruns != ["2329"]:
            errs.append(f"a burst past the pass's listing left the outage wait before its lane ran green: model {calls}, reruns {reruns}")
        if pass_attempt(pr4, back) != "rerun" or reruns != ["2329", "2003"]:
            errs.append(f"a burst's head was not rerun once its lane ran green elsewhere: reruns {reruns}")
        module.red_lanes = lambda repo, sha: ["guardrails", "lint", "test"]
        # A queued PR whose own gate is red is one the queue skips and keeps labelled, so the fixer reruns it like any other.
        forge["queue"], forge["statuses"][head] = "on", [{"context": f"pr / gate ({lane}) (pull_request)", "status": "failure",
                                                          "description": "Failing after 9m"} for lane in ("guardrails", "lint", "test")]
        forge["events"], notes[:] = [{"type": "label", "label": {"name": "queue"}, "user": {"login": "jack"}, "body": "1",
                                      "created_at": m.ISO(m.time.time() - 3600)}], []
        if pass_attempt(labelled(pr, "queue"), after) != "rerun" or reruns[-1:] != ["2329"] or len(reruns) != 3:
            errs.append(f"a queued PR red in an outage was left to a queue that skips it: reruns {reruns}, {posted[-1][-200:]!r}")
        forge["queue"], forge["events"], forge["statuses"][head] = "off", [], []
        # A PR the queue will build and a person's draft are theirs: past the outage, each gets the comment alone.
        drafted = [{"type": "change_title", "old_title": "t", "new_title": m.forge_pr.DRAFT + "t", "user": {"login": "jack"}}]
        for held, events, builds, hold in ((labelled(pr, "queue"), [], True, "the merge queue builds it"),
                                           (dict(pr, title=m.forge_pr.DRAFT + "t"), drafted, False, "a draft a person holds")):
            forge["events"], notes[:], count = events, [], len(reruns)
            with m.mock.patch.object(module, "queue_builds", lambda pr, labels, builds=builds: builds):
                said = pass_attempt(held, after)
                notes[:], told = [row()], len(posted)
                again = pass_attempt(held, after), len(posted) - told
            if said != "shared" or hold not in posted[-1] or again != ("waiting", 0) or len(reruns) != count:
                errs.append(f"{hold} took an act, or its comment did not say why it takes none: {said}, {again}, {posted[-1][-200:]!r}")
        forge["events"] = []
        # A rerun the forge refuses after its row gets one row more, in the forge's words, and the head is a person's.
        refusals = ((lambda ns: print(f"#{ns.number} is left CLOSED: the forge refused the reopen three times") or 1, "left CLOSED"),
                    (lambda ns: (_ for _ in ()).throw(SystemExit(f"#{ns.number}: 502 Bad Gateway")), "502 Bad Gateway"),
                    (lambda ns: (_ for _ in ()).throw(m.subprocess.TimeoutExpired("fgj", 60)), "timed out after 60"))
        for refuse, words in refusals:
            notes[:], count = [], len(reruns)
            with m.mock.patch.object(m.forge_pr, "cmd_rerun", refuse), m.contextlib.redirect_stdout(m.io.StringIO()):
                said = pass_attempt(pr, after)
            if said != "handoff" or "verdict=rerun" not in posted[-2] or "stop=rerun" not in posted[-1] or words not in posted[-1]:
                errs.append(f"a rerun the forge refused ({words}) read {said}: {posted[-1][-300:]!r}")
            notes[:], calls[:] = [dict(row(), body=posted[-2]), row()], []
            for found in (after, None):
                if pass_attempt(pr, found) != "waiting" or calls or len(reruns) != count:
                    errs.append(f"a head whose rerun the forge refused ({words}) was rerun or fixed again: model {calls}, reruns {reruns[count:]}")
        state = m.pr_queue.state_of(m.pr_queue.facts(dict(pr, updated_at=m.ISO(m.time.time())), notes, [], m.pr_review.on_head, {"jack"}))
        if state[:2] != ("fixer handed off", "person"):
            errs.append(f"the queue's state report reads a refused rerun as {state[:2]}, not a person's")
        # The flake path's rerun is held the same way when the forge refuses it.
        notes[:], quiet["for"] = [], m.QUIET
        with m.mock.patch.object(m.forge_pr, "cmd_rerun", refusals[0][0]), m.contextlib.redirect_stdout(m.io.StringIO()), \
                m.mock.patch.object(module, "fix", lambda pr, **kw: (_ for _ in ()).throw(m.Flaky("the lanes pass in the clone"))):
            said = pass_attempt(pr, None)
            notes[:] = [dict(row(), body=posted[-2]), row()]
            again = pass_attempt(pr, None)
        if said != "handoff" or "stop=rerun" not in posted[-1] or again != "waiting":
            errs.append(f"a flake's rerun the forge refused read {said}, then {again}: {posted[-1][-200:]!r}")
        notes[:], quiet["for"] = [], 0
        # A flake behind main whose rerun failed again gets main merged in once, its row first; red again it is a person's.
        # #2680's guardrails failed on a selfcheck main had fixed, and the rerun of its old head went to a person.
        pushed, quiet["for"] = [], m.QUIET
        with m.contextlib.redirect_stdout(m.io.StringIO()), m.mock.patch.object(m.forge_pr, "ancestor", lambda *a: False), \
                m.mock.patch.object(module, "conflicts", lambda pr, push=False: pushed.append(push) or []), \
                m.mock.patch.object(module, "fix", lambda pr, **kw: (_ for _ in ()).throw(m.Flaky("the lanes pass in the clone"))):
            first = pass_attempt(pr, None)
            notes[:] = [row()]
            merged = pass_attempt(pr, None), posted[-1]
            notes.append(row())
            again = pass_attempt(pr, None)
        if (first, merged[0], again) != ("rerun", "rerun", "handoff") or "stop=behind" not in merged[1] or pushed.count(True) != 1:
            errs.append(f"a flake behind main read {first}, {merged[0]}, {again} with pushes {pushed}: {merged[1][-200:]!r}")
        notes[:], quiet["for"] = [], 0
        # Main's red test lane is left to the gate path, which reruns the head's failing tests at main and waits only on
        # those main fails too; #2064's next commit after its red over main's was its own.
        forge["base"], quiet["for"], count = "failure", 0, len(posted)
        ownbase = m.recorded("own-base-11-07", "2026-11-07T13:28:30Z")
        pr6 = dict(pr, number=2064, head=dict(pr["head"], sha=next(s for s in ownbase[1] if s.startswith("9542349d"))))
        for one, found, lanes in ((pr2, own, ["guardrails", "test"]), (pr6, ownbase, ["test"])):
            module.red_lanes = lambda repo, sha, lanes=lanes: lanes
            if pass_attempt(one, found) != "wait" or issues or len(posted) != count:
                errs.append(f"#{one['number']}'s test lane red over main's waited on main, past the gate's comparison of its tests: {posted[count:]}")
        # A lane with no test names waits on main's red: one unsized issue per lane, found by the alarm label, and one
        # comment per lane and issue. #2123 on 11-09, guardrails red beside main's; its next commit was its own.
        based = m.recorded("base-11-09", "2026-11-09T05:39:39Z")
        pr5 = dict(pr, number=2123, head=dict(pr["head"], sha=next(s for s in based[1] if s.startswith("814cd33f"))))
        module.red_lanes, notes[:] = (lambda repo, sha: ["guardrails"]), []
        said, titles = pass_attempt(pr5, based), sorted(i["title"] for i in issues)
        if said != "base-red" or titles != [m.RED_TITLE.format("guardrails", "main")] or "verdict=base-red" not in posted[-1]:
            errs.append(f"guardrails red at main's tip read {said} with issues {titles}")
        if any(i.get("milestone") or i["labels"] != [9] for i in issues):
            errs.append(f"a red-main issue carries a size or a milestone, which folds an alarm into a due date: {issues}")
        notes[:], count = [row()], len(posted)
        if pass_attempt(pr5, based) != "waiting" or len(posted) != count or calls:
            errs.append("a head waiting on main's red lane commented again or paid a model")
        issues[0]["state"] = "closed"
        if pass_attempt(pr5, based) != "base-red" or len(issues) != 2 or "#51" not in posted[-1]:
            errs.append(f"a lane whose issue was closed while main stays red waited on the closed issue: {posted[-1][-200:]!r}")
        # The wait's bound: once main's lane is green the head reruns once, and red again it takes today's path at once.
        # A main whose run of the lane was cancelled says nothing, so no rerun is spent on it.
        forge["base"], notes[:] = "cancelled", [row()]
        if pass_attempt(pr5, based) == "rerun" or "2123" in reruns:
            errs.append("a head waiting on main's red lane was rerun on a main the forge did not say was green")
        forge["base"] = "success"
        if pass_attempt(pr5, based) != "rerun" or reruns[-1:] != ["2123"] or "verdict=rerun" not in posted[-1]:
            errs.append(f"a head red beside main's red lane was not rerun once main went green: reruns {reruns}, {posted[-1][-200:]!r}")
        notes.append(row())
        if pass_attempt(pr5, based) != "wait" or reruns.count("2123") != 1:
            errs.append(f"a head still red after main went green and its rerun waited on main again: reruns {reruns}")
        forge["base"] = "failure"
        # A stacked PR's parent branch red is that PR's own: its child waits on it with a comment and no issue.
        # Its parent's open head is the branch's tip, so the comment names that PR and the state report waits on its author.
        stacked, made, notes[:] = dict(pr2, base={"ref": "jack/parent"}, updated_at=m.ISO(m.time.time())), len(issues), []
        module.red_lanes = lambda repo, sha: ["guardrails"]
        forge["tip"] = next(s for s, n in own[1].items() if n == 2205)
        if pass_attempt(stacked, own) != "base-red" or len(issues) != made or "jack/parent" not in posted[-1] or "#2205" not in posted[-1]:
            errs.append(f"a red parent branch opened an issue or did not name its PR: {len(issues) - made} issue(s), {posted[-1][-200:]!r}")
        notes[:], count, forge["tip"] = [row()], len(posted), ""
        if pass_attempt(stacked, own) != "waiting" or len(posted) != count:
            errs.append("a child waiting on its red parent commented twice")
        if (state := m.pr_queue.state_of(m.pr_queue.facts(stacked, notes, [], m.pr_review.on_head, {"jack"}))[:2]) != ("parent red", "parent's author"):
            errs.append(f"the queue's state report reads a child waiting on its red parent as {state}, not waiting on that parent's author")
        forge["base"] = "success"
        m.settle_base_red("o/r", {"main"})
        if any(i.get("state") != "closed" for i in issues):
            errs.append(f"main's lane issues outlived a main the forge has green: {[i.get('state') for i in issues]}")
        # Past 50 open alarms the bot's own issue sits on a later page, and a first page alone opens its twin.
        issues[:] = [{"number": n, "title": f"other {n}", "user": {"login": m.pr_review.BOT}, "labels": []} for n in range(100, 160)]
        issues.append({"number": 7, "title": m.RED_TITLE.format("test", "main"), "user": {"login": m.pr_review.BOT}, "labels": []})
        if (m.forge_pr.alarm_of("o/r", m.RED_TITLE.format("test", "main")) or {}).get("number") != 7:
            errs.append("the red-main issue on the second page of alarms was not found")
        issues[:], notes[:] = [], []
        quiet["for"], forge["files"] = m.QUIET, [{"filename": "scripts/pr_autofix.py"}]
        said = pass_attempt(pr, None)
        if said != "handoff" or calls or "stop=bots" not in posted[-1] or "tries now" in posted[-1]:
            errs.append(f"a PR that changes the bots read {said}, model {calls}: {posted[-1][-300:]!r}")
        notes[:], count = [row()], len(posted)
        if pass_attempt(pr, None) != "waiting" or len(posted) != count:
            errs.append("a PR that changes the bots was told twice on one head")
        # A file list the forge does not answer leaves the PR this pass, is counted on its head, and is said on the third.
        notes[:], forge["files"], count = [], None, len(posted)
        for n in range(1, m.FILES_PASSES + 2):
            if pass_attempt(pr, None) != "unread" or calls or len(posted) != count + (n >= m.FILES_PASSES):
                errs.append(f"an unread file list on pass {n} read as a fix, or said {len(posted) - count} time(s)")
        if "verdict=unread" not in posted[-1]:
            errs.append(f"the third unread pass said {posted[-1][-200:]!r}")
        forge["files"] = []
        pass_attempt(pr, None)
        if not m.pr_queue.old_status(forge["statuses"].get(head, []), m.FILES_CONTEXT).startswith("changed files read"):
            errs.append("a file list read again left the unread count running, so three would not be three in a row")
        calls[:] = []
        spend = lambda dollars, verdict="pushed", extra="": {"user": {"login": m.pr_review.BOT}, "created_at": m.ISO(m.time.time() - 3600), "body":
                                                          f"<!-- yi-autofix -->\n<!-- yi-autofix-meta pr=2329 from={head[:12]}{extra} cost={dollars:.4f} verdict={verdict} -->\n"}
        for spent, day, want, verdict in ((m.CAP_PR - m.PRICE["low"] - 0.01, 0.0, ["gate"], "handoff"), (m.CAP_PR - m.PRICE["low"], 0.0, [], "capped"),
                                          (0.0, m.CAP_DAY - m.PRICE["low"] - 0.01, ["gate"], "handoff"), (0.0, m.CAP_DAY - m.PRICE["low"], [], "day-capped")):
            notes[:], calls[:], count = [spend(spent)], [], len(posted)
            said = pass_attempt(pr, None, day)
            if calls != want or said != verdict:
                errs.append(f"${spent:.2f} spent on the PR and ${day:.2f} today read {said}, model {calls}, not {want}")
            if not want and (len(posted) != count + (not day) or not day and f"${m.PRICE['low']:.2f}" not in posted[-1]):
                errs.append(f"a fix the cap stops at ${spent:.2f} and ${day:.2f} today posted {posted[count:]}, which must name its price once")
        notes[:] = [spend(m.CAP_PR - m.PRICE["low"]), dict(row(), body=next((b for b in reversed(posted) if "verdict=capped" in b), ""))]
        calls[:], count = [], len(posted)
        if pass_attempt(pr, None) != "capped" or calls or len(posted) != count:
            errs.append("a head whose model call the PR cap refused ran again inside the window, or said so twice")
        # An attempt that ends with no model call, a flake's rerun or the host's own repair, is never a cap's to refuse.
        forge["free"], notes[:] = True, [spend(m.CAP_PR + 5)]
        for day in (0.0, m.CAP_DAY - 0.01, m.CAP_DAY):
            calls[:] = []
            if pass_attempt(pr, None, day) != "handoff" or calls != ["gate"]:
                errs.append(f"an attempt that calls no model was refused past the caps (${day:.2f} today): {calls}")
        forge.pop("free")
        # Past the day cap a gate fix still runs its lanes, and its model call is refused; a findings fix waits whole.
        calls[:], notes[:] = [], []
        if pass_attempt(pr, None, m.CAP_DAY) != "day-capped" or calls:
            errs.append(f"a day whose cap a model call met paid another: {calls}")
        # Turns paid before the day cap refused the next are a ledger row, so the PR's and the day's sums count them.
        forge["paid"], count = 1.5, len(posted)
        said = pass_attempt(pr, None, m.CAP_DAY - m.PRICE["low"])
        forge.pop("paid")
        if said != "day-capped" or len(posted) != count + 1 or "verdict=capped" not in posted[-1] or "$1.50" not in posted[-1]:
            errs.append(f"turns paid before the day cap read {said} and posted {posted[count:]}, not one capped row naming $1.50")
        # A day-cap row the forge would not take is kept in the lost rows' alarm, which the next pass posts from first.
        forge["paid"], count = 1.5, len(posted)
        forge["refuse"].add("comment")
        with m.mock.patch.object(m.time, "sleep", lambda secs: None):
            said = pass_attempt(pr, None, m.CAP_DAY - m.PRICE["low"])
        forge["refuse"].clear()
        forge.pop("paid")
        lost = [i for i in issues if i.get("title") == m.LOST_TITLE]
        if said != "day-capped" or len(posted) != count or len(lost) != 1 or "verdict=capped" not in lost[0].get("body", "") or "$1.50" not in lost[0]["body"]:
            errs.append(f"a day-cap row the forge refused read {said}, posted {posted[count:]}, lost-row alarms {lost}")
        issues[:] = [i for i in issues if i.get("title") != m.LOST_TITLE]
        # A gate start too late for its red lanes says so once a head; lanes no whole pass holds are one alarm row and no comment.
        notes[:], count, module.red_lanes = [], len(posted), (lambda repo, sha: ["desktop"])
        late = lambda: m.attempt("o/r", pr, AREA, False, None, 0.0, m.time.time() + 600)
        first, said = late(), len(posted) - count
        notes[:] = [row()]
        again, twice = late(), len(posted) - count
        module.red_lanes, notes[:] = (lambda repo, sha: ["desktop", "test", "lint", "guardrails"]), []
        never = late()
        boxed = [i for i in issues if i.get("title") == m.BOX_TITLE]
        if (first, again, never) != ("late", "late", "late") or (said, twice) != (1, 1) or len(posted) - count != 1 or calls \
                or len(boxed) != 1 or "desktop, test, lint, guardrails" not in boxed[0].get("body", ""):
            errs.append(f"late gate starts read {first}, {again}, {never}, posted {len(posted) - count} comment(s), alarms {boxed}")
        issues[:] = [i for i in issues if i.get("title") != m.BOX_TITLE]
        module.red_lanes = lambda repo, sha: ["guardrails"]
        blocked = [{"n": 2, "sha": head, "verdict": "blocked", "findings": [{"severity": "high", "lens": "correctness", "path": "a.rs", "claim": "c", "line": 1}]}]
        with m.mock.patch.object(m.pr_review, "rounds_of", lambda *a: blocked), m.mock.patch.object(module, "fix", lambda pr, **kw: calls.append(kw["kind"])):
            if pass_attempt(pr, None, m.CAP_DAY) != "capped" or calls:
                errs.append(f"a findings fix past the day cap reached a worker: {calls}")
        # A forge read that times out in the shared-red rule costs this PR its pass and nothing else.
        notes[:], count, forge["base"], calls[:] = [], len(posted), "timeout", []
        if pass_attempt(pr, sweep) != "unread" or len(posted) != count or calls:
            errs.append(f"a timed-out base read in the shared-red rule did not leave the PR to the next pass: {posted[count:]}, model {calls}")
        forge["base"] = "success"
        # Under the split every verdict's row names its arm and tier, so arm_outcomes counts the misses too.
        two = [{"severity": "medium", "lens": "correctness", "path": "a.rs", "claim": "c", "line": 1}] * 2
        missed = lambda pr, **kw: (_ for _ in ()).throw(m.Missed("the stand-in model changed nothing"))
        with m.mock.patch.dict(m.os.environ, {"FIXER_TIER_SPLIT": "on"}), m.mock.patch.object(module, "prior_fixes", lambda *a, **k: 1), \
                m.mock.patch.object(module, "last_tier", lambda *a: 0), m.mock.patch.object(module, "fix", missed), \
                m.mock.patch.object(m.pr_review, "rounds_of", lambda *a: [{"n": 2, "sha": head, "verdict": "blocked", "findings": two}]):
            said, want = pass_attempt(pr, None), m.findings_tier(two, 0, 1, 1, True, 2329, 2)
        meta = m.re.search(r"yi-autofix-meta[^\n]*", posted[-1]).group(0)
        if said != "missed" or f"arm={want[1]}" not in meta or f"tier={m.TIER_NAMES[m.TIERS.index(want[0])]}" not in meta:
            errs.append(f"a missed attempt in the tier split left its arm {want} off its row: {meta}")
        # A pass gives a fix 45 minutes of turns and its own end as the only kill: #2692 was killed at 46 minutes of a 90-minute pass.
        notes[:], given, pass_ends = [], [], m.time.time() + m.PASS_SECS
        with m.mock.patch.object(module, "fix", lambda pr, **kw: given.append((kw["ends"], kw.get("wall"))) or (_ for _ in ()).throw(m.Handoff("stood in"))):
            m.attempt("o/r", pr, AREA, False, None, 0.0, pass_ends)
        if len(given) != 1 or given[0][1] != pass_ends or not given[0][0] <= pass_ends - 600:
            errs.append(f"a pass ending at {pass_ends:.0f} gave its fix (turns' end, kill) {given}")
    finally:
        for (mod, name), value in zip(stub, saved):
            setattr(mod, name, value)
    return errs


def free_handoff_selfcheck(m):
    """#2751: a head its own commit subjects or a workflow refuses is handed off before a paid turn, on a conflict fix only while
    the base left what the gate reads alone; every other refusal goes to the model. Each stand-in probe marks that it ran."""
    errs, tmp = [], m.pathlib.Path(m.tempfile.mkdtemp(prefix="yi-autofix-free-"))
    bare, ran = tmp.parent / (tmp.name + "-remote.git"), lambda gate: tmp.parent / f"{tmp.name}-ran-{gate}"
    git = lambda *a: m.sh(tmp, "git", "-c", "user.name=t", "-c", "user.email=t@t", *a)
    errs += [f"the free check's gate {gate} is not in HOPELESS or has no one script under scripts/guardrails/" for gate in m.READS
             if gate not in m.HOPELESS or len(list((m.ROOT / "scripts/guardrails").glob(f"check_{gate}*.py"))) != 1]
    mark = lambda gate: f"import pathlib, subprocess, sys\n'hook' in sys.argv or pathlib.Path({str(ran(gate))!r}).touch()\n"
    deps = (mark("deps") + "n, cap = (int(pathlib.Path(p).read_text()) for p in ('Cargo.lock', 'scripts/guardrails/baselines/deps_budget.json'))\n"
            "print(f'FAIL deps (25 direct / {n} transitive)\\n  transitive deps {n} > {cap}' if n > cap else 'ok   deps')\nsys.exit(n > cap)\n")
    style = (mark("commit_style") + "log = subprocess.run(['git', 'log', '--format=%h %s', 'HEAD', '--not', 'origin/main'], capture_output=True, text=True)\n"
             "rows = log.stdout.splitlines()\nbad = [row for row in rows if row.endswith(' seed')]\n"
             "print(f'FAIL commit_style ({len(rows)} commits)' + ''.join(f'\\n  {b} — does not start with a capital letter' for b in bad) if bad "
             "else 'ok   commit_style')\nsys.exit(bool(bad))\n")
    flows = (mark("workflows") + "off = [str(p) for p in pathlib.Path('.forgejo/workflows').glob('*.yml') if 'offforge' in p.read_text()]\n"
             "gap = pathlib.Path('skills.txt').exists() and 'gap' in pathlib.Path('skills.txt').read_text()\n"
             "lines = [f'{p}:1: `uses: x` is fetched from off the forge' for p in off] + ['`just install-skills <dest>` landed no har/SKILL.md'] * gap\n"
             "print('FAIL workflows' + ''.join(f'\\n  {line}' for line in lines) if lines else 'ok   workflows')\nsys.exit(bool(lines))\n")
    gates = ("check_deps_budget.py", "check_commit_style.py", "check_workflows.py")
    runner = lambda names: m.gate_runner(names, "hook")

    def commit(name, files, base=None, subject=None):
        if base:
            git("checkout", "-q", "-f", "-B", name, base)
        for path, text in files.items():
            (tmp / path).parent.mkdir(parents=True, exist_ok=True)
            (tmp / path).write_text(text)
            (tmp / path).chmod(0o755 if path.startswith("scripts/hooks/") else 0o644)
        git("add", "-A"); git("commit", "-qm", subject or name); git("push", "-q", "-f", "origin", name)
    try:
        git("init", "-q", "-b", "main")
        m.sh(tmp.parent, "git", "init", "-q", "--bare", str(bare)); git("remote", "add", "origin", str(bare))
        commit("main", {"f.txt": "a\n", "Cargo.lock": "182\n", "scripts/guardrails/baselines/deps_budget.json": "182\n",
                        "scripts/guardrails/check_deps_budget.py": deps, "scripts/guardrails/check_commit_style.py": style,
                        "scripts/guardrails/check_workflows.py": flows, "scripts/guardrails/check_guardrails.sh": runner(gates),
                        "scripts/hooks/pre-commit": "#!/bin/sh\nexec sh scripts/guardrails/check_guardrails.sh\n"})
        commit("seeded", {"f.txt": "mine\n"}, "main", "seed")
        commit("offforge", {".forgejo/workflows/x.yml": "offforge\n"}, "main")
        for name in ("heavy", "laden"):
            commit(name, {"Cargo.lock": "184\n", "f.txt": "mine\n"}, "main")
        commit("unhooked", {"f.txt": "mine\n"}, "main", "seed")
        git("update-index", "--chmod=-x", "scripts/hooks/pre-commit"); git("commit", "-qm", "seed"); git("push", "-q", "-f", "origin", "unhooked")
        commit("unlisted", {"f.txt": "mine\n", "scripts/guardrails/check_guardrails.sh": runner(("check_deps_budget.py", "check_workflows.py"))}, "main", "seed")
        commit("gapped", {".forgejo/workflows/y.yml": "fine\n", "skills.txt": "gap\n", "f.txt": "mine\n"}, "main")
        commit("fine", {"f.txt": "mine\n"}, "main")
        commit("main", {"f.txt": "theirs\n"}, "main")
        commit("relaxed", {"scripts/guardrails/check_commit_style.py": "print('ok   commit_style')\n"}, "main")
        git("fetch", "-q", "origin")

        def run(ref, kind, base="main"):
            asked = []
            for gate in ("deps", "commit_style", "workflows"):
                ran(gate).unlink(missing_ok=True)

            def model(prompt, schema, cwd, **_):
                asked.append(prompt)
                (m.pathlib.Path(cwd) / ("skills.txt" if "FAIL workflows" in prompt else "f.txt")).write_text(f"resolved {kind} {len(asked)}\n")
                if "drop a crate" in prompt:
                    (m.pathlib.Path(cwd) / "Cargo.lock").write_text("182\n")
                return {"summary": "resolved", "declined": []}
            head = m.sh(tmp, "git", "rev-parse", f"origin/{ref}").stdout.strip()
            rnd = {"n": 3, "verdict": "blocked", "findings": [{"lens": "correctness", "severity": "high", "claim": "drop a crate", "path": "f.txt", "line": 1}]}
            try:
                got = m.fix({"number": 7, "title": "t", "body": "Closes #1.", "head": {"sha": head, "ref": ref}, "base": {"ref": base}},
                            ask=model, root=tmp, kind=kind, rnd=rnd if kind == "findings" else None)
            except RuntimeError as err:
                got = err
            return got, asked
        pushed = lambda got, kind: isinstance(got, dict) and got["kind"] == kind
        said = "this branch as found, before any model was asked, fails a check no model can change:\n"
        # #2726: subjects the fixer never rewrites, and a workflow behind its wall, are handed off before any turn on either kind.
        for ref, words in (("seeded", "FAIL commit_style (1 commits)\n  "), ("offforge", "FAIL workflows\n  .forgejo/workflows/x.yml:1: `uses: x`")):
            for kind in ("findings", "conflict"):
                got, asked = run(ref, kind)
                if asked or not (isinstance(got, m.Handoff) and str(got).startswith(said + words)):
                    errs.append(f"a {kind} fix on {ref} asked {len(asked)} model turn(s) and read {got!r}")
        # The base relaxed the style gate since the fork, so the merged tree may pass a subject the head's own copy refuses.
        got, asked = run("seeded", "conflict", "relaxed")
        if not pushed(got, "conflict") or len(asked) != 1:
            errs.append(f"a conflict fix whose base changed the style gate read {got!r} after {len(asked)} turn(s)")
        # A turn can cure a deps refusal, by dropping a crate or in the merge: never probed, so the model is asked on both kinds.
        got, asked = run("heavy", "conflict")
        if len(asked) != 1 or not isinstance(got, m.Handoff) or "transitive deps 184 > 182" not in str(got) or ran("deps").exists():
            errs.append(f"a conflict fix on a head over its deps budget read {got!r} after {len(asked)} turn(s), the deps probe run={ran('deps').exists()}")
        got, asked = run("laden", "findings")
        if not pushed(got, "findings") or len(asked) != 1 or ran("deps").exists():
            errs.append(f"a findings fix that drops a crate over the deps budget read {got!r} after {len(asked)} turn(s), the deps probe run={ran('deps').exists()}")
        # What the head's hook never runs is never probed: no executable hook, or a gate its guardrails runner does not list.
        for ref in ("unhooked", "unlisted"):
            got, asked = run(ref, "conflict")
            if not pushed(got, "conflict") or len(asked) != 1:
                errs.append(f"a conflict fix on {ref}, whose hook runs no style gate, read {got!r} after {len(asked)} turn(s)")
        # A workflows refusal a model can cure, outside the wall, goes to the model and its hook repair, as before.
        got, asked = run("gapped", "conflict")
        if not pushed(got, "conflict") or len(asked) != 2 or "FAIL workflows" not in asked[1]:
            errs.append(f"a head with a skills gap the hook refuses read {got!r} after {len(asked)} turn(s)")
        # A branch that left the workflows gate's reads alone answers as at its fork, so that probe is not run.
        for kind in ("conflict", "findings"):
            got, asked = run("fine", kind)
            if not pushed(got, kind) or len(asked) != 1 or ran("workflows").exists() or not ran("commit_style").exists():
                errs.append(f"a {kind} fix on a head no gate refuses read {got!r} after {len(asked)} turn(s), the workflows probe "
                            f"run={ran('workflows').exists()}, the style probe run={ran('commit_style').exists()}")
    finally:
        m.shutil.rmtree(tmp, ignore_errors=True)
        m.shutil.rmtree(bare, ignore_errors=True)
        for gate in ("deps", "commit_style", "workflows"):
            ran(gate).unlink(missing_ok=True)
    return errs


def classes_selfcheck(m):
    """The 2026-12-10..13 failure classes, each from its recorded comment. A runner-broken build (#2907's guardrails lane, a
    build script running a deleted scratch tree's path) and a commit hook past its time (#2888) wait unpaid as `deferred`; a
    first turn the lanes squeezed under ten minutes (#2867's 379 s) is `slow` at $0; a file_size refusal (#2822's daemon.rs,
    1003 against 1000) is named before turn one and handed off after one turn, never climbed; a head's cut past SPLIT is handed off free."""
    errs, tmp = [], m.pathlib.Path(m.tempfile.mkdtemp(prefix="yi-autofix-classes-"))
    infra = (m.STOPS / "lane-infra.txt").read_text()
    try:
        for name, text, broken in (("#2907's lane", infra, True), ("a build script failing in the clone itself",
                                                                       infra.replace("tmp/yi-autofix-tree-kxo7a9uq/w/", "clone/"), False)):
            (tmp / "just").write_text(f"#!/bin/sh\ncat <<'EOF'\n{text}EOF\nexit 1\n")
            (tmp / "just").chmod(0o755)
            with m.mock.patch.dict(m.os.environ, {"PATH": f"{tmp}:{m.os.environ['PATH']}"}):
                try:
                    got = m.lane_failures(tmp, ["guardrails"])[0]
                except RuntimeError as err:
                    got = err
            if broken != isinstance(got, RuntimeError) or broken and m.verdict_of(got, []) != "deferred":
                errs.append(f"{name} read {got!r}, not {'a deferred stop' if broken else 'a refusal for the model'}")
        crossed = lambda err: m.rebuilt(m.sent(err)["raised"], m.sent(err)["args"])
        hook = crossed(m.subprocess.TimeoutExpired(("git", "-c", "core.hooksPath=scripts/hooks", "commit", "-q", "-F", "-"), 1200))
        lane = crossed(m.subprocess.TimeoutExpired(["just", "lane", "test"], 1200))
        if (m.verdict_of(hook, []), m.verdict_of(lane, [])) != ("deferred", "missed"):
            errs.append(f"#2888's hook timeout and a lane timeout read {m.verdict_of(hook, [])} and {m.verdict_of(lane, [])}, not deferred and missed")
        calls = []
        answer = lambda prompt, model, *rest: calls.append(prompt) or {"summary": "s"}
        desk = "`just lane desktop` failed:\nerror: test failed, to rerun pass `-p yi-phone --lib`"
        for room, want in ((379 + 120, "Slow"), (1200 + 120, "returned")):
            calls[:] = []
            answer.__dict__.pop("used", None)
            try:
                m.climbed(answer, m.TIERS[0], desk, lambda refused: "fix it", lambda said: None, m.time.time() + 1299 + room, need=1299, first=True)
                got = "returned"
            except m.Slow:
                got = "Slow"
            if got != want or len(calls) != (want == "returned"):
                errs.append(f"a first turn with {room} s left read {got} after {len(calls)} turn(s), not {want}")
        # #2966: a desktop lane done 1,023 s into an attempt of max(ATTEMPT_SECS, two p90 runs and two turns), 17 minutes into the
        # 90-minute job, left 637 s; the pass's end, less the commit hook's time, holds a first turn and its re-run, and nothing past it.
        began, need = m.time.time() - 1023, m.LANE_P90["desktop"]
        ends = began + max(m.ATTEMPT_SECS, 2 * need + 2 * m.MIN_TURN)
        for wall, want in ((m.time.time() - 17 * 60 + m.PASS_SECS - 120, "returned"), (m.time.time() + need + 700 + m.FIX_SECS, "Slow")):
            calls[:] = []
            answer.__dict__.pop("used", None)
            try:
                m.climbed(answer, m.TIERS[0], desk, lambda refused: "fix it", lambda said: None, m.borrowed(ends, wall, need), need=need, first=True)
                got = "returned"
            except m.Slow:
                got = "Slow"
            if got != want or len(calls) != (want == "returned"):
                errs.append(f"#2966's desktop lane with the pass ending in {int(wall - m.time.time())} s read {got} after {len(calls)} turn(s), not {want}")
        size = ("FAIL file_size\n  crates/acp/src/daemon.rs: 1003 production lines, 996 at the fork; a file past 1000 may not grow, split it "
                "at a seam first\n")
        firsts = {}
        for refused, want in ((size, "Handoff"), (size.replace("file_size", "fn_size"), "Missed")):
            calls[:] = []
            answer.__dict__.pop("used", None)
            try:
                m.climbed(answer, m.TIERS[0], refused, lambda refused: "fix it", lambda said: refused, m.time.time() + 36000, who="the commit hook")
                got = "returned"
            except (m.Handoff, m.Missed) as err:
                got = type(err).__name__
            if got != want or (len(calls) == 1) != (want == "Handoff"):
                errs.append(f"a {refused.split()[1]} refusal no turn met read {got} after {len(calls)} turn(s), not {want}")
            firsts[want] = calls[0] if calls else ""
        if "a file may not grow on a branch" not in firsts["Handoff"] or "a file may not grow on a branch" in firsts["Missed"]:
            errs.append("a turn at a file_size refusal was not given the gate's own rule, or another gate's turn was")
        git = lambda *a: m.sh(tmp, "git", "-c", "user.name=t", "-c", "user.email=t@t", *a).stdout.strip()
        fns = lambda n: "".join(f"fn f{i}() {{}}\n" for i in range(n))
        big = tmp / "crates/acp/src/daemon.rs"
        big.parent.mkdir(parents=True)

        def commit(n):
            big.write_text(fns(n))
            git("add", "-A"); git("commit", "-qm", f"{n} lines")
            return git("rev-parse", "HEAD")
        git("init", "-q", "-b", "main")
        fork = commit(989)
        commit(1003)
        got = m.ceilings(tmp, fork, fork)
        answer.ceilings = got
        m.turned(answer, "p", m.TIERS[0])
        if got != [("crates/acp/src/daemon.rs", 1003, 1000)] or "net lines in it are at most -3" not in calls[-1]:
            errs.append(f"a head grown to 1003 lines read {got} and told the turn {calls[-1][-300:]!r}")
        commit(996)
        if m.ceilings(tmp, fork, fork) != [("crates/acp/src/daemon.rs", 996, 1000)]:
            errs.append(f"a head at 996 lines, four under its limit, read {m.ceilings(tmp, fork, fork)}")
        commit(996 + 63)
        try:
            m.ceilings(tmp, fork, fork)
            errs.append("a head 59 lines past file_size, a cut past SPLIT, bought a turn")
        except m.Handoff as err:
            if "1059 production lines, 59 past its 1000" not in str(err):
                errs.append(f"a head past SPLIT was handed off saying {err}")
    finally:
        m.shutil.rmtree(tmp, ignore_errors=True)
    return errs + paid_misses_selfcheck(m)


def base_lane_selfcheck(m):
    errs, rows, saved = [], {}, (m.forge_pr.git, m.forge_pr.fgj_api)
    try:
        m.forge_pr.git = lambda *a, **k: "c0\nc1" if a[0] == "rev-list" else ""
        m.forge_pr.fgj_api = lambda method, path, payload=None, timeout=None: {"statuses": rows[path.split("/")[-2]]}
        for newest, want in ((("failure", "Has been cancelled"), m.forge_pr.UNREAD), (("success", "Has been skipped"), m.forge_pr.UNREAD)):
            rows.update(c0=[{"context": "pr / gate (test) (push)", "status": newest[0], "description": newest[1]}],
                        c1=[{"context": "pr / gate (test) (push)", "status": "success", "description": "Successful in 9m"}])
            got = m.base_lane("o/r", "main")
            if got != want:
                errs.append(f"a base whose newest test lane was {newest[1]!r} read {got!r}, not {want!r}, by walking to an older green run")
    finally:
        m.forge_pr.git, m.forge_pr.fgj_api = saved
    return errs


def scratch_build_selfcheck(m):
    """A base trial leaves the clone's next build alone: real cargo over two crates, where the head adds a method the base lacks.
    With one target dir for both, the build after an edit to the crate that calls it is #3134's E0599, on a method the head has."""
    errs, home = [], m.pathlib.Path(m.tempfile.mkdtemp(prefix="yi-autofix-scratch-"))
    toolchain = m.re.search(r'^channel = "([^"]+)"', (m.ROOT / "rust-toolchain.toml").read_text(), m.re.M)[1]
    kinds = lambda method: f"pub struct Kind;\n{method}"
    try:
        for name, suffix in (("own", m.SCRATCH), ("shared", "")):
            clone = home / name / "clone"
            git = lambda *a: m.sh(clone, "git", "-c", "user.name=t", "-c", "user.email=t@t", *a)
            for crate, needs in (("kinds", ""), ("calls", '[dependencies]\nkinds = { path = "../kinds" }\n')):
                (clone / crate / "src").mkdir(parents=True)
                (clone / crate / "Cargo.toml").write_text(f'[package]\nname = "{crate}"\nversion = "0.1.0"\nedition = "2021"\n{needs}')
            (clone / "Cargo.toml").write_text('[workspace]\nmembers = ["kinds", "calls"]\nresolver = "2"\n')
            (clone / "kinds/src/lib.rs").write_text(kinds(""))
            (clone / "calls/src/lib.rs").write_text("pub fn call() {}\n")
            git("init", "-q", "-b", "main"); git("add", "-A"); git("commit", "-qm", "base"); git("update-ref", "refs/remotes/origin/main", "HEAD")
            (clone / "kinds/src/lib.rs").write_text(kinds("impl Kind {\n    pub fn priority(&self) {}\n}\n"))
            (clone / "calls/src/lib.rs").write_text("pub fn call() {\n    kinds::Kind.priority()\n}\n")
            git("add", "-A"); git("commit", "-qm", "head")
            check = lambda cwd: m.subprocess.run(["cargo", "check", "--offline"], cwd=cwd, capture_output=True, text=True, env=m.scrubbed())
            with m.mock.patch.dict(m.os.environ, {"CARGO_TARGET_DIR": str(home / name / "target"), "RUSTUP_TOOLCHAIN": toolchain}), \
                    m.mock.patch.object(m, "SCRATCH", suffix):
                ran = [check(clone), m.at_base(clone, "main", set(), lambda base, _: (check(base),))]
                with (clone / "calls/src/lib.rs").open("a") as edited:
                    edited.write("// a fix\n")
                ran.append(check(clone))
                kept = m.os.environ["CARGO_TARGET_DIR"]
                with m.scratch_worktree(clone, "HEAD") as trial:
                    after = check(trial)
            if name == "own" and after.returncode:
                errs.append(f"a base trial broke the head trial after it: {after.stderr[-400:]}")
            if ran[0].returncode or ran[1].returncode or kept != str(home / name / "target"):
                errs.append(f"the {name} trial's own builds failed or it left CARGO_TARGET_DIR at {kept}: {(ran[0].stderr + ran[1].stderr)[-400:]}")
            elif name == "own" and ran[2].returncode:
                errs.append(f"a base trial broke the clone's next build: {ran[2].stderr[-400:]}")
            elif name == "shared" and "error[E0599]" not in ran[2].stderr:
                errs.append(f"one target dir for the clone and a base trial still built the head, so this case proves nothing: {ran[2].stderr[-400:]}")
    finally:
        m.shutil.rmtree(home, ignore_errors=True)
    return errs


def paid_misses_selfcheck(m):
    """#2867's paid misses: a desktop test the worker fails at the base too (a socket path the clone made too long) buys no turn;
    the lane runs on past it, so a red it hid in a later binary goes to the model and a lane green without it is handed off at $0;
    a red the base passes goes to the model as found. The fixer's scratch path leaves that socket within Linux's 107 bytes. #2896's:
    a guardrail that crashed with no FAIL row of its own still hands the turn its rule. The lane fixture is that test's real failure."""
    errs, tmp, bins = [], *(m.pathlib.Path(m.tempfile.mkdtemp(prefix=p)) for p in ("yi-autofix-paid-", "yi-autofix-paid-bin-"))
    lane, later = m.STOPS / "lane-desktop-socket.txt", m.STOPS / "lane-libtest.txt"
    test = "start::tests::quitting_writes_a_cancelled_answer_for_the_ask_that_waits"
    try:
        git = lambda *a: m.sh(tmp, "git", "-c", "user.name=t", "-c", "user.email=t@t", *a)
        (tmp / "desktop").mkdir()
        (tmp / "desktop/Cargo.toml").write_text("[workspace]\n")
        (tmp / "scripts").mkdir()
        (tmp / "scripts/lane_scope.py").write_text("print('--workspace')\n")
        git("init", "-q", "-b", "main"); git("add", "-A"); git("commit", "-qm", "base")
        git("update-ref", "refs/remotes/origin/main", "HEAD")
        (bins / "just").write_text(f"#!/bin/sh\ncat '{lane}'\nexit 1\n")
        (bins / "cargo").write_text(f"#!/bin/sh\necho \"$PWD $*\" >> '{bins}/args'\ncase \"$*\" in *--skip*) f='{bins}/rest';; *) f='{bins}/red';; esac\n"
                                    "[ -f \"$f\" ] || exit 0\ncat \"$(cat \"$f\")\"\nexit 101\n")
        for stand_in in ("just", "cargo"):
            (bins / stand_in).chmod(0o755)
        with m.mock.patch.dict(m.os.environ, {"PATH": f"{bins}:{m.os.environ['PATH']}"}):
            for name, red, rest in (("the worker's red alone", lane, None), ("the worker's red before the PR's", lane, later), ("the PR's red", None, None)):
                for path, fixture in ((bins / "args", None), (bins / "red", red), (bins / "rest", rest)):
                    path.write_text(str(fixture)) if fixture else path.unlink(missing_ok=True)
                try:
                    got = m.lane_failures(tmp, ["desktop"])[0]
                except m.Handoff as err:
                    got = m.rebuilt(m.sent(err)["raised"], m.sent(err)["args"])
                runs = (bins / "args").read_text().splitlines() if (bins / "args").exists() else []
                base = [r for r in runs if f"/desktop test --profile gate -p yi-desktop --lib -- --exact {test}" in r and "yi-autofix-tree-" in r]
                past = [r for r in runs if r == f"{m.os.path.realpath(tmp)}/desktop test --profile gate --workspace --no-fail-fast -- --exact --skip {test}"
                        or r == f"{tmp}/desktop test --profile gate --workspace --no-fail-fast -- --exact --skip {test}"]
                want = {"the worker's red alone": isinstance(got, m.Handoff) and test in str(got) and "passes here without them" in str(got),
                        "the worker's red before the PR's": isinstance(got, str) and "tests::a_narrow_pane_keeps_its_gutter" in got
                        and f"they fail at origin/main here too: {test}" in got,
                        "the PR's red": isinstance(got, str) and "path must be shorter than SUN_LEN" in got and not past}[name]
                if not want or len(base) != 1 or (red and len(past) != 1):
                    errs.append(f"{name} read {str(got)[:300]!r} after cargo ran {runs}")
    finally:
        m.shutil.rmtree(tmp, ignore_errors=True)
        m.shutil.rmtree(bins, ignore_errors=True)
    # The clone sits at TMPDIR/yi-autofix-XXXXXXXX/work/clone (workspace), and the quit test binds under it at a pid of up to 7 digits.
    found = m.re.search(r'export TMPDIR="\$\(dirname "\$GITHUB_WORKSPACE"\)/([^"]+)"', (m.ROOT / ".forgejo/workflows/autofix.yml").read_text())
    socket = f"/workspace/apex/{found and found[1]}/yi-autofix-{'x' * 8}/work/clone/desktop/crates/app/../../target/in5/quit-4194304.sock"
    if not found or len(socket.encode()) > 107:
        errs.append(f"the fixer's clone puts #2867's test socket at {len(socket.encode())} bytes, past Linux's 107: {socket}")
    crashed = ("FAIL /usr/local/bin/python3.12 scripts/guardrails/check_scan.py --changed (exit 1, printed no FAIL line)\n"
               "  Traceback (most recent call last):\n")
    if "The scan gate's rule, from scripts/guardrails/check_scan.py" not in m.rules_note(crashed):
        errs.append("#2896's crashed check_scan.py row handed its turn no rule")
    return errs


def main_red_selfcheck(m):
    """#2822, #2823: a fix whose tree fails a gate on an item origin/main fails itself buys no turn, before the first or after a
    hook refusal; an item of the PR's own, or a gate's advice alone, still goes to the model. The fixtures are #2822's hook
    refusal (its fixer comment of 2026-12-12 08:32Z) and main's own guardrails at bee8ca2e1, the contributor's identity scrubbed."""
    errs, tmp = [], m.pathlib.Path(m.tempfile.mkdtemp(prefix="yi-autofix-main-red-"))
    hook, main = ((m.STOPS / name).read_text() for name in ("hook-main-red.txt", "main-red.txt"))
    want = {"fn_size": ["crates/console/src/app/mouse.rs"], "public_surface": ["docs/CHANGELOG.md", "docs/changes/2026-12-07-intake-goes-live.md"]}
    if m.from_main(hook, lambda: {"guardrails": main}) != want:
        errs.append(f"#2822's hook refusal read {m.from_main(hook, lambda: {'guardrails': main})} against main's own, not {want}")
    moved = hook.replace("mouse.rs:171", "mouse.rs:172").replace("live.md:15:", "live.md:14:")
    if sorted(m.from_main(moved, lambda: {"guardrails": main})) != sorted(want):
        errs.append("a main item one line lower in the fix's tree read as the PR's own")
    own = "FAIL public_surface\n  docs/mine.md:3: Someone.Else@corp.example\n" + main.split("\n", 6)[6]
    if m.from_main(own, lambda: {"guardrails": main}):
        errs.append(f"a refusal sharing only a gate's advice with main read as main's: {m.from_main(own, lambda: {'guardrails': main})}")
    # The guard in the repair loop, on the recorded refusal: no turn is bought.
    calls = []
    answer = lambda prompt, model, *rest: calls.append(model) or {"summary": "s"}
    for have, bought in (({"g": main}, 0), ({}, 1)):
        answer.main, calls[:] = (lambda have=have: have), []
        try:
            m.climbed(answer, m.TIERS[0], hook, lambda refused: "fix it", lambda said: None, m.time.time() + 3600, who="the commit hook")
            got = "returned"
        except m.MainRed as err:
            got = err
        if len(calls) != bought or isinstance(got, m.MainRed) == bool(bought):
            errs.append(f"the recorded refusal with main's own failures {'known' if have else 'green'} bought {len(calls)} turn(s) and read {got!r}")
    bare = tmp.parent / (tmp.name + "-remote.git")
    git = lambda *a: m.sh(tmp, "git", "-c", "user.name=t", "-c", "user.email=t@t", *a)
    advice = ("\n  the mirror would publish these: drop the path in scripts/mirror/exclude.txt, reword"
              "\n  a commit's message, or substitute the text in replace.txt (docs/FORGE.md, D172)")
    fn_size = ("import pathlib, sys\nlines = pathlib.Path('crates/console/src/app/mouse.rs').read_text().splitlines()\n"
               "at = next(i for i, l in enumerate(lines, 1) if l.startswith('fn press'))\nn = len(lines) - at + 1\n"
               "print(f'FAIL fn_size\\n  crates/console/src/app/mouse.rs:{at} fn press: {n} lines > 150' if n > 150 else 'ok   fn_size')\nsys.exit(n > 150)\n")
    surface = ("import pathlib, sys\nhits = [f'{p}:{i}: {l[:120]}' for p in sorted(pathlib.Path('docs').rglob('*.md'))\n"
               "        for i, l in enumerate(p.read_text().splitlines(), 1) if '@corp.example' in l]\n"
               f"print('FAIL public_surface' + ''.join(f'\\n  {{h}}' for h in hits) + {advice!r} if hits else 'ok   public_surface')\nsys.exit(bool(hits))\n")
    runner = (f"PY={m.sys.executable}\nfail=0\nrun() {{ \"$@\" || fail=1; }}\nrun \"$PY\" scripts/guardrails/check_fn_size.py\n"
              "run \"$PY\" scripts/guardrails/check_public_surface.py\nexit $fail\n")
    press = lambda above, n: "".join(f"// {i}\n" for i in range(above)) + "fn press() {\n" + "    x();\n" * (n - 2) + "}\n"
    leak = "The identity check compared commit addresses as exact strings, so a commit authored `Someone.Else@corp.example` was refused\n"

    def commit(name, files, base=None):
        if base:
            git("checkout", "-q", "-f", "-B", name, base)
        for path, text in files.items():
            (tmp / path).parent.mkdir(parents=True, exist_ok=True)
            (tmp / path).write_text(text)
            (tmp / path).chmod(0o755 if path.startswith("scripts/hooks/") else 0o644)
        git("add", "-A"); git("commit", "-qm", f"Commit {name}"); git("push", "-q", "-f", "origin", name)
    try:
        git("init", "-q", "-b", "main")
        m.sh(tmp.parent, "git", "init", "-q", "--bare", str(bare)); git("remote", "add", "origin", str(bare))
        commit("main", {"f.txt": "a\n", "crates/console/src/app/mouse.rs": press(2, 20), "docs/x.md": "fine\n",
                        "scripts/guardrails/check_fn_size.py": fn_size, "scripts/guardrails/check_public_surface.py": surface,
                        "scripts/guardrails/check_guardrails.sh": runner, "scripts/hooks/pre-commit": "#!/bin/sh\nexec sh scripts/guardrails/check_guardrails.sh\n"})
        commit("old", {"f.txt": "mine\n"}, "main")
        commit("own", {"f.txt": "mine\n", "docs/mine.md": "a\nb\nSomeone.Else@corp.example\n"}, "main")
        commit("main", {"f.txt": "theirs\n", "crates/console/src/app/mouse.rs": press(170, 155),
                        "docs/changes/2026-12-07-intake-goes-live.md": "\n" * 14 + leak}, "main")
        commit("new", {"f.txt": "mine\n"}, "main")
        commit("moved", {"f.txt": "mine\n", "crates/console/src/app/mouse.rs": press(171, 155)}, "main")
        git("fetch", "-q", "origin")

        def run(ref, kind):
            asked = []

            def model(prompt, schema, cwd, **_):
                asked.append(prompt)
                cwd = m.pathlib.Path(cwd)
                if "FAIL public_surface" in prompt and (cwd / "docs/mine.md").exists():
                    (cwd / "docs/mine.md").write_text("a\nb\nc\n")
                else:
                    (cwd / "f.txt").write_text(f"resolved {kind} {len(asked)}\n")
                return {"summary": "resolved", "declined": []}
            head = m.sh(tmp, "git", "rev-parse", f"origin/{ref}").stdout.strip()
            rnd = {"n": 3, "verdict": "blocked", "findings": [{"lens": "correctness", "severity": "high", "claim": "say mine", "path": "f.txt", "line": 1}]}
            try:
                got = m.fix({"number": 7, "title": "t", "body": "Closes #1.", "head": {"sha": head, "ref": ref}, "base": {"ref": "main"}},
                            ask=model, root=tmp, kind=kind, rnd=rnd if kind == "findings" else None)
            except RuntimeError as err:
                got = err
            return got, asked
        # Main's red rides into a merge, and into a head that forked after it, a line lower or not: stopped before any turn.
        for ref, kind in (("old", "conflict"), ("new", "findings"), ("moved", "findings")):
            got, asked = run(ref, kind)
            if asked or not isinstance(got, m.MainRed) or got.gates != {"fn_size": want["fn_size"], "public_surface": [want["public_surface"][1]]}:
                errs.append(f"a {kind} fix on {ref}, whose tree carries main's own red, asked {len(asked)} turn(s) and read {got!r}")
        # A head that forked before main went red fails public_surface on its own file alone: the model fixes it, hook repair and all.
        got, asked = run("own", "findings")
        if not (isinstance(got, dict) and got["kind"] == "findings") or len(asked) != 2 or "docs/mine.md" not in asked[1]:
            errs.append(f"a findings fix whose own file fails a gate main fails elsewhere read {got!r} after {len(asked)} turn(s)")
    finally:
        m.shutil.rmtree(tmp, ignore_errors=True)
        m.shutil.rmtree(bare, ignore_errors=True)
    return errs


def chatter_selfcheck(m):
    """#2907: a guardrails lane's refusal handed a model a green bot selfcheck's chatter, `error: answer contains no JSON value`
    and a canned `error[E0308]`, beside its FAIL rows. The fixer runs that lane quiet, as `just check` does, so only failures show."""
    tmp = m.pathlib.Path(m.tempfile.mkdtemp(prefix="yi-autofix-chatter-"))
    chatter = "\n".join(m.STOPS.joinpath("hook-main-red.txt").read_text().splitlines()[9:])
    (tmp / "just").write_text(f"#!/bin/sh\necho 'FAIL fn_size'\necho '  a.rs:1 fn f: 151 lines > 150'\n"
                              f"[ \"$2\" = 'guardrails --quiet' ] || cat <<'EOF'\n{chatter}\nEOF\nexit 1\n")
    (tmp / "just").chmod(0o755)
    try:
        with m.mock.patch.dict(m.os.environ, {"PATH": f"{tmp}:{m.os.environ['PATH']}"}):
            refused = m.lane_failures(tmp, ["guardrails"])[0]
    finally:
        m.shutil.rmtree(tmp, ignore_errors=True)
    return [] if "FAIL fn_size" in refused and "error" not in refused else [f"a guardrails lane's refusal carried a green gate's chatter: {refused!r}"]


def main_red_flow_selfcheck(m, labelled):
    """What attempt() does with main's own red: a base-red row naming the gates, no label and no retry spent; silence while
    main still fails one of them, whoever asks, a new try once it passes them all; a person past the retries when it keeps coming back."""
    errs, posted, notes, pr_review, forge_pr, calls = [], [], [], m.pr_review, m.forge_pr, []
    pr = {"number": 1, "title": forge_pr.DRAFT + "t", "labels": [{"name": "autofix"}], "head": {"sha": "abc", "repo": {"full_name": "o/r"}},
          "base": {"ref": "main"}}
    api = lambda method, path, body=None, **k: method == "POST" and posted.append((body or {}).get("body", "")) or ({"id": 1} if method == "POST" else [] if "/files?" in path else {})
    red = m.MainRed({"fn_size": ["crates/console/src/app/mouse.rs"], "public_surface": ["docs/x.md"]})

    def fixing(pr, **kw):
        calls.append(kw["kind"])
        raise red
    still = {"main": {"check_fn_size.py": "FAIL fn_size\n  a.rs:1 fn f: 151 lines > 150\n"}}
    with m.mock.patch.object(forge_pr, "fgj_api", api), m.mock.patch.object(pr_review, "comments", lambda repo, n: notes), \
            m.mock.patch.object(m, "fix", fixing), m.mock.patch.object(m, "main_fails", lambda root: still["main"]):
        labelled[:] = []
        said = m.attempt("o/r", pr, {})
        if said != "base-red" or ("autofix:failed", True) in labelled or ("autofix", False) not in labelled or len(posted) != 1 \
                or "verdict=base-red" not in posted[0] or "gates=fn_size,public_surface" not in posted[0] or "waiting on main" not in posted[0]:
            errs.append(f"main's own red read {said} with labels {labelled}: {posted[-1][:300] if posted else 'no row'!r}")
        notes.append({"user": {"login": pr_review.BOT}, "body": posted[-1], "created_at": m.ISO(m.time.time() - 60)})
        if m.attempt("o/r", pr, {}) != "waiting" or len(calls) != 1 or len(posted) != 1:
            errs.append(f"a head waiting on main's red fixed again ({len(calls)} call(s)) or spoke ({len(posted)} row(s))")
        if m.misses(notes) or m.stops(notes):
            errs.append("main's own red counted as a miss or a stop, so a later try climbs or the label stays")
        still["main"] = {}
        m.attempt("o/r", pr, {})
        if len(calls) != 2:
            errs.append("a head whose main passes the gates it waited on was not tried again")
        notes[:] = [notes[0]] * (m.RETRIES + 1)
        if m.attempt("o/r", pr, {}) != "handoff" or "again after" not in posted[-1]:
            errs.append(f"main's red that keeps coming back around one head was not handed to a person: {posted[-1][:200]!r}")
    return errs


def foreign_status_cases(m):
    """A `yi/*` status no gate names, the fixer's own `yi/autofix` or one unknown, in any state, moves no reader of a head."""
    errs, at = [], "2026-11-24T10:00:00Z"
    base = [{"context": f"pr / gate ({lane}) (pull_request)", "status": status, "description": "Failing after 9m", "updated_at": at}
            for lane, status in (("lint", "success"), ("test", "failure"), ("guardrails", "pending"))]
    pr = {"number": 1, "title": "t", "state": "open", "labels": [], "updated_at": at, "head": {"sha": "a" * 40}, "base": {"ref": "main"}}

    def reads(rows):
        with m.mock.patch.object(m.forge_pr, "fgj_api", lambda *a, **k: {"statuses": rows}):
            found = m.pr_queue.facts(pr, [], rows, m.pr_review.on_head, {"jack"})
            return (m.forge_pr.decide(pr, m.forge_pr.job_states(m.forge_pr.as_jobs(rows)), [*m.pr_queue.LANES, "title"], False), found["gate"],
                    found["since"], m.pr_queue.state_of(found)[0], m.red_lanes("o/r", pr["head"]["sha"]), m.forge_pr.rerun_waits(pr))
    want = reads(base)
    for context, status in m.itertools.product((m.FILES_CONTEXT, "yi/unknown"), ("success", "pending", "failure", "error")):
        if (got := reads([{"context": context, "status": status, "description": "x", "updated_at": "2026-11-24T11:00:00Z"}] + base)) != want:
            errs.append(f"a {status} `{context}` status moved a reader: {got}, not {want}")
    return errs


def streak_cases(m):
    """The red-streak rule over #2653's m.recorded outage: where five heads in a row starts, where the six-hour listing loses
    it and the open alarm keeps it, and the one more rerun once the lane is green elsewhere."""
    bad, module, guard = [], m, "`gate (guardrails)` failed on 20 heads in a row"
    for name, piece, at, prefix, want in (("#2657's second red, twelve heads in", "streak-12-05", "2026-12-05T00:10:00Z", "69726210", 12),
                                          ("#2659's first red, two heads in after #2656's green", "streak-12-05", "2026-12-04T20:00:00Z", "177da49f", 2),
                                          ("#2662's red, the fifth head", "streak-12-05", "2026-12-04T21:30:00Z", "617739df", 5),
                                          ("#2656's second red, the fourth head", "streak-12-05", "2026-12-04T21:05:00Z", "72040f83", 4)):
        records, heads = m.recorded(piece, at)
        got, back = m.red_streak(records, next(sha for sha in heads if sha.startswith(prefix)), "guardrails")
        if len(got) != want or back is not None:
            bad.append(f"{name}: {len(got)} heads, back {back}, not {want} and none")
    # A stand-in moved from #2657's m.recorded red to before #2656's green, which the streak must stop at.
    first = next(r for r in m.json.loads((m.OUTAGE / "tasks.json").read_text())["slices"]["streak-12-05"]
                 if r["name"] == "gate (guardrails)" and r["status"] == "failure")
    records, heads = m.recorded("streak-12-05", "2026-12-04T20:00:00Z", [dict(first, id=1, head_sha="f" * 40, created_at="2026-12-04T18:20:00Z",
                                                                            updated_at="2026-12-04T18:30:00Z")])
    if len(m.red_streak(records, next(sha for sha in heads if sha.startswith("177da49f")), "guardrails")[0]) != 2:
        bad.append("a red before #2656's green guardrails counted into the streak after it")
    rows, opened, closed, waits = [], [], [], []
    stubs = {"alarm_of": lambda repo, title: {"number": 5, "body": guard} if opened else None,
             "alarm": lambda repo, ids, title, body: opened.append(body), "rerun_waits": lambda pr: waits}
    saved = {k: getattr(m.forge_pr, k) for k in stubs}
    try:
        m.forge_pr.__dict__.update(stubs)
        with m.mock.patch.object(module, "head_rows", lambda notes, sha, verdict: rows if verdict == "rerun" else []), \
                m.mock.patch.object(module, "cleared", lambda repo, title, why, still=None: closed.append(title)):
            ask = lambda piece, at, prefix, err=m.Flaky("x"): m.fleet_red("o/r", {}, {"number": 1, "head": {"sha": next(
                sha for sha in m.recorded(piece, at)[1] if sha.startswith(prefix))}}, [], ["guardrails"],
                dict(zip(("records", "heads"), m.recorded(piece, at))), err)
            if ask("streak-12-05", "2026-12-04T21:05:00Z", "72040f83") is not None or opened:
                bad.append("four heads red in a row held a PR or opened the alarm")
            if ask("streak-12-05", "2026-12-04T21:30:00Z", "617739df", m.BaseRed("main", set())) is not None:
                bad.append("a red the fixer's clone fails too read as the streak's")
            if ask("streak-12-05", "2026-12-04T21:30:00Z", "617739df") != "waiting" or len(opened) != 1:
                bad.append(f"the fifth head red in a row was not held under one alarm: {opened}")
            if ask("streak-heal-12-06", "2026-12-06T02:10:00Z", "3e17993c") != "waiting" or len(opened) != 1:
                bad.append("#2668's red, past the six-hour listing, was not held by the open alarm")
            rows[:] = [{"at": "2026-12-06T02:00:00Z"}]
            said = ask("streak-heal-12-06", "2026-12-06T07:00:00Z", "3e17993c")
            if not (said or "").endswith("reruns once more") or closed != [m.STREAK_TITLE]:
                bad.append(f"#2668 was not rerun once after #2671's green guardrails: {said!r}, closed {closed}")
            waits.append("gate (test)")
            if ask("streak-heal-12-06", "2026-12-06T07:00:00Z", "3e17993c") != "waiting":
                bad.append("a rerun owed while the gate's jobs were pending was handed off")
            rows[:] = [{"at": "2026-12-06T07:00:00Z"}]
            if ask("streak-heal-12-06", "2026-12-06T07:30:00Z", "3e17993c") is not None:
                bad.append("a head rerun after the green was rerun again rather than taking today's path")
    finally:
        m.forge_pr.__dict__.update(saved)
    return bad


def day_sign_selfcheck(m):
    """The day cap's sign: opened once with the day it names, kept that day, closed by a later day's first pass."""
    errs, issues = [], []

    def api(method, path, payload=None, timeout=None):
        if method == "POST":
            issues.append(dict(payload, number=70 + len(issues), user={"login": m.pr_review.BOT}))
            return issues[-1]
        if method == "PATCH" and refused:
            return {"message": "database is locked"}
        if method == "PATCH":
            return issues[int(m.re.search(r"/issues/(\d+)$", path).group(1)) - 70].update(payload) or issues[-1]
        return [i for i in issues if i.get("state") != "closed"] if "page=1" in path else []
    refused = False
    with m.mock.patch.object(m.forge_pr, "fgj_api", api), m.contextlib.redirect_stdout(m.io.StringIO()):
        steps = (m.day_sign("o/r", {"area:forge-ci": 9}, "2026-11-24"), m.day_sign("o/r", {"area:forge-ci": 9}, "2026-11-24", 59.9),
                 m.day_sign("o/r", {"area:forge-ci": 9}, "2026-11-24", 60.1), m.day_sign("o/r", {"area:forge-ci": 9}, "2026-11-25"))
        # A later day whose close of the earlier alarm is refused keeps that one alarm, and opens none beside it.
        closed, refused = issues[0].pop("state", None), True
        stale = m.day_sign("o/r", {"area:forge-ci": 9}, "2026-11-26", 60.1)
    if steps != (False, True, True, False) or closed != "closed" or issues[0]["labels"] != [9]:
        errs.append(f"the day cap's sign read {steps} over {issues}")
    if stale or len(issues) != 1:
        errs.append(f"a refused close of an earlier day's sign read {stale} and left {len(issues)} alarm(s)")
    return errs


def batch_books_selfcheck(m, branch, attempt, landed):
    """#2690, #2691: four misses where a complete fix grew a ratchet by a line or two the fixer may price, and a model turn
    was bought to shrink it, or none was left. The host prices it the first time on every path."""
    errs, lib, start = [], "crates/a/src/k.rs", "".join(f"pub fn k{i}() {{}}\n" for i in range(3))
    grow = lambda text: lambda cwd: (cwd / lib).write_text((cwd / lib).read_text() + text)
    turns = lambda *edits: lambda cwd, n: edits[n - 1](cwd) if n <= len(edits) else None
    rename = lambda cwd: (cwd / lib).write_text((cwd / lib).read_text().replace("fn k0", "fn d0"))
    line, book = "// Incident: the census.\npub fn c() {}\n", lambda name: f"docs/changes/2026-01-02-{name}.md"
    priced = lambda name, n: "---\nissue: Refs #41\nraise: crate a +%d%s\n---\nX.\n" % (n, ", comments +1" if n > 3 else "")
    # Four findings, three a batch: the first batch's comment line is priced as the hook judges it, and the second batch goes on.
    # The PR cut five lines of crate a and added three, so the room the model is told of is two.
    cut = "".join(landed("main", "crates/a/src/lib.rs").splitlines(True)[:-5])
    branch("batch", {lib: start, "crates/a/src/lib.rs": cut, book("batch"): "---\nissue: Refs #41\n---\nX.\n"}, "origin/main")
    got, asked = attempt("batch", turns(grow(line), rename), k=4)
    if not isinstance(got, dict) or len(asked) != 2 or "raised its ceiling by 1" not in got["summary"] \
            or "as this branch stood before the fix: crate a 2, test lines 0, comment lines 0. Stay inside it" not in asked[0] \
            or landed("batch", lib) != start.replace("fn k0", "fn d0") + line or landed("batch", book("batch")) != "---\nissue: Refs #41\nraise: comments +1\n---\nX.\n":
        errs.append(f"a batch's owed comment line read {type(got).__name__} {str(got)[:400]!r} after {len(asked)} turn(s)")
    # The second batch grows the raise the first one priced: the pushed change file says it once, at both batches' sum.
    branch("batch-sum", {lib: start, book("batch-sum"): priced("batch-sum", 3)}, "origin/main")
    got, asked = attempt("batch-sum", turns(grow("// Incident: one.\npub fn c() {}\n"), grow("// Incident: two.\npub fn d() {}\n")), k=4)
    if not isinstance(got, dict) or len(asked) != 2 or landed("batch-sum", book("batch-sum")) != "---\nissue: Refs #41\nraise: crate a +7, comments +2\n---\nX.\n":
        errs.append(f"a raise two batches grew read {type(got).__name__} {str(got)[:300]!r}: {landed('batch-sum', book('batch-sum'))!r}")
    # A second batch that adds a comment run past the two-line cap and never shrinks it is undone and left for the next round,
    # its repair turns told to shrink it; the first batch is pushed and no raise is written for the run.
    branch("batch-cap", {lib: start, book("batch-cap"): priced("batch-cap", 3)}, "origin/main")
    got, asked = attempt("batch-cap", turns(rename, grow("// Incident: one.\n// two.\n// three.\npub fn c() {}\n")), k=4)
    if not isinstance(got, dict) or "finding(s) 4" not in got["summary"] or len(asked) < 3 or "Shrink the fix" not in asked[2] \
            or landed("batch-cap", lib) != start.replace("fn k0", "fn d0") or landed("batch-cap", book("batch-cap")) != priced("batch-cap", 3):
        errs.append(f"a batch past the comment cap read {type(got).__name__} {str(got)[:300]!r} after {len(asked)} call(s)")
    # A gate fix that clears its lane and adds a comment line is priced on its one turn; one whose second turn takes the
    # line back out, after the lane refused the first, leaves no `comments` raise at all.
    lane = "sh scripts/hooks/pre-commit || exit 1\nif grep -q BUG notes.txt; then echo 'FAIL notes'; echo '  notes.txt holds BUG'; exit 1; fi\n"
    clear = lambda cwd: (cwd / "notes.txt").write_text("ok\n")
    back = lambda cwd: (clear(cwd), (cwd / lib).write_text(start))
    for name, edit, calls, want in (("gate", lambda cwd: (clear(cwd), grow(line)(cwd)), 1, 5), ("fit", turns(grow("// Incident: one.\n"), back), 2, 3)):
        branch(name, {lib: start, "notes.txt": "BUG\n", "justfile": "lane name:\n    sh lane.sh\n", "lane.sh": lane, "needs.sh": "exit 0\n",
                      book(name): priced(name, 3)}, "origin/main")
        with m.mock.patch.object(m, "NEEDS", m.pathlib.Path("needs.sh")):
            got, asked = attempt(name, edit if name == "fit" else lambda cwd, n: edit(cwd), kind="gate", lanes=["books"])
        if not isinstance(got, dict) or len(asked) != calls or ("raised its ceiling by 1" in got["summary"]) != (want > 3) \
                or landed(name, book(name)) != priced(name, want):
            errs.append(f"a gate fix ({name}) read {type(got).__name__} {str(got)[:300]!r} after {len(asked)} turn(s): {landed(name, book(name))!r}")
    # The last of the attempt's turns makes the fix: its comment line is priced with no turn left to buy.
    last = m.TIER_TURNS * len(m.TIERS)
    branch("spent", {lib: start, book("spent"): priced("spent", 3)}, "origin/main")
    got, asked = attempt("spent", lambda cwd, n: grow(line)(cwd) if n == last else None)
    if len(asked) != last or not isinstance(got, dict) or "raised its ceiling by 1" not in got["summary"] or landed("spent", book("spent")) != priced("spent", 5):
        errs.append(f"a fix whose turns were spent read {type(got).__name__} {str(got)[:300]!r} after {len(asked)} turn(s): {landed('spent', book('spent'))!r}")
    # A conflict whose resolution adds a comment line is priced with the merge, on its one model call. Main moves from here on.
    branch("cf", {lib: start, "side.txt": "ours\n", book("cf"): priced("cf", 3)}, "origin/main")
    branch("main", {"side.txt": "theirs\n"})
    got, asked = attempt("cf", lambda cwd, n: ((cwd / "side.txt").write_text("both\n"), grow(line)(cwd)), kind="conflict")
    if not isinstance(got, dict) or len(asked) != 1 or "raised its ceiling by 1" not in got["summary"] or landed("cf", book("cf")) != priced("cf", 5):
        errs.append(f"a conflict fix's owed comment line read {type(got).__name__} {str(got)[:300]!r} after {len(asked)} call(s): {landed('cf', book('cf'))!r}")
    # The branch declares crate a +5 in a change file main holds, the head measures 3 and the fix adds 2: the PR's own file
    # prices 5, the fix's 2 and the carried 3, never the carried 5 on top of the fix's 2.
    held = "docs/changes/2026-01-01-held.md"
    branch("main", {held: "---\nissue: Refs #3\n---\nHeld.\n"})
    branch("carry", {lib: start, held: "---\nissue: Refs #3\nraise: crate a +5\n---\nHeld.\n"}, "origin/main")
    got, asked = attempt("carry", turns(grow("pub fn c() {}\npub fn d() {}\n")))
    mine = f"docs/changes/{m.datetime.datetime.now(m.datetime.timezone.utc).date().isoformat()}-pr-9.md"
    if not isinstance(got, dict) or len(asked) != 1 or landed("carry", held) != "---\nissue: Refs #3\n---\nHeld.\n" \
            or landed("carry", mine) != "---\nissue: Closes #41\nraise: crate a +5\n---\nDraw the thing.\n" \
            or "raised its ceiling by 2" not in got["summary"]:
        errs.append(f"a fix over a carried raise read {type(got).__name__} {str(got)[:300]!r} after {len(asked)} call(s): {landed('carry', mine)!r}")
    # The same fix with a comment run past the cap: the first pass crosses and carries the branch's whole +5, said in the
    # summary, and the repair turn that takes the run out keeps that sentence beside the fix's own raise of 2.
    branch("carry-cap", {lib: start, held: "---\nissue: Refs #3\nraise: crate a +5\n---\nHeld.\n"}, "origin/main")
    got, asked = attempt("carry-cap", turns(grow("// Incident: one.\n// two.\n// three.\npub fn c() {}\npub fn d() {}\n"),
                                            lambda cwd: (cwd / lib).write_text(start + "pub fn c() {}\npub fn d() {}\n")))
    if not isinstance(got, dict) or len(asked) != 2 or "Carried raise: crate a +5 that the branch declared" not in got["summary"] \
            or "raised its ceiling by 2" not in got["summary"] or landed("carry-cap", mine) != "---\nissue: Closes #41\nraise: crate a +5\n---\nDraw the thing.\n":
        errs.append(f"a crossing fix over a carried raise read {type(got).__name__} {str(got)[:400]!r} after {len(asked)} call(s): {landed('carry-cap', mine)!r}")
    return errs


def forged_marks_selfcheck(m, day, mark):
    """The steps line under marks a pull request's own code forged: fixed words only, short, quick to refuse, and no word of it a failure class."""
    errs = []
    # A mark the PR's code forged names no step: no markup, mention, token or model id of its own reaches the line, and it stays short.
    token = "T0K" * 40
    forged = m.steps(mark(("10:00:01", f"lanes <!--x-->@someone[link](u){token} start"), ("10:00:02", "model turn 1 starts on evil/model"),
                        ("10:00:03", f"model turn 7 starts on {m.TIERS[0][0]}<!--"), ("10:00:04", "lanes test start")) * 500
                   + "99:99:99 autofix: the commit starts\n24:00:00 autofix: the commit starts\n", day, day + 9)
    long = m.steps(mark(("10:00:01", "lanes " + "x" * 200_000), ("10:00:02", "lanes test " + "y" * 200 + " start"),
                      ("10:00:03", f"model turn 1\u0662 starts on {m.TIERS[0][0]}"), ("10:00:04", "the commit starts")), day, day + 9)
    if m.steps("99:99:99 autofix: the commit starts\n24:00:00 autofix: the commit starts\n", day, day + 9):
        errs.append("a mark at no hour of the day named a step")
    if not m.re.fullmatch(r"steps: setup [0-9]+m[0-9]{2}s · commit [0-9]+m[0-9]{2}s", long):
        errs.append(f"a mark past 160 characters or with a digit no ASCII has named a step: {long[:200]!r}")
    if any(bad in forged for bad in ("<", "@", "[", token, "evil", "T0K")) or len(forged) > 1000 or not forged.endswith(" · …"):
        errs.append(f"forged marks reached the steps line ({len(forged)} characters): {forged[:200]!r}")
    every = m.steps(mark(*((f"10:{i:02d}:00", what) for i, what in enumerate([*(f"lanes {lane} start" for lane in m.LANES),
                  *(f"model turn {n} starts on {model}" for n, (model, _) in enumerate(m.TIERS, 1)), "the commit hook starts", "the commit hook passed",
                  "the base trial starts", "the commit starts"]))), day, day + 3600)
    if [words for _, words in m.CLASSES if words and m.re.search(words, every)] or every.count(" · ") != len(m.LANES) + len(m.TIERS) + 4:
        errs.append(f"a steps line can move the day report's class of a failure: {every}")
    return errs


def alike_selfcheck(m):
    """A test red at the base too, in nextest 0.9.143's own output run on 2026-12-09: shown by its returned error or its panic,
    and the box says each one's rows, cut loud past 80. Incident: box task 74206 named five such tests and no line of why."""
    named = {"secret_capture::a_pasted_token_is_masked_before_the_model_sees_it", "daemon_send::an_upgrade_waits_for_a_running_turn_then_the_host_moves_onto_the_sent_build"}
    rows = "\n".join(m.failing_rows((m.STOPS / "lane-nextest.txt").read_text().splitlines(), named))
    errs = [] if "Error: Os { code: 2" in rows and "does not say what it waits on" in rows and "remove_stops_the_service" not in rows \
        and rows.count("Error: Os") == 1 else [f"a failing nextest test's rows read {rows!r}"]
    red = lambda clone, lanes, base_ref="main", alike=None: (alike.extend(f"    Error: row {n}" for n in range(81)), ("", {("b", "t::x")}, set()))[1]
    with m.mock.patch.object(m, "unready", lambda *a: ""), m.mock.patch.object(m, "lane_failures", red):
        said = m.boxed(m.pathlib.Path("/nonexistent"), ["test"])["red"]
    if not all(want in said for want in ("1 test(s) fail in the fixer's worker at origin/main too", "t::x", "Error: row 79", "1 more lines cut at 80")) or "row 80" in said:
        errs.append(f"the box named a test red at the base without its rows, or past its cap silently: {said[-300:]!r}")
    return errs


def spent_selfcheck(m, labelled):
    """The provider's recorded refusals through attempt(): one of the key for spend (a 403 past its limit, a 402 out of
    credits) defers, halts the pass and opens one alarm naming neither the key nor a link; a 402 for one request only defers."""
    errs, opened, posted, pr_review, forge_pr = [], [], [], m.pr_review, m.forge_pr
    pr = {"number": 1, "title": forge_pr.DRAFT + "t", "labels": [{"name": "autofix"}], "head": {"sha": "abc", "repo": {"full_name": "o/r"}},
          "base": {"ref": "main"}}
    api = lambda method, path, body=None, **k: method == "POST" and posted.append((body or {}).get("body", "")) or ({"id": 1} if method == "POST" else [] if "/files?" in path else {})
    for row in pr_review.recorded_errors():
        if row["reads"] != "spent" and "HTTP 402" not in row["text"]:
            continue
        def broke(pr, text=row["text"], **kw):
            raise m.forge.Unanswered(text)
        m.fix, spent = broke, row["reads"] == "spent"
        for have in (None, {"number": 62}):
            labelled[:], opened[:], posted[:] = [], [], []
            with m.mock.patch.object(forge_pr, "alarm_of", lambda repo, title, *a, have=have, **k: have if title == pr_review.SPENT_TITLE else None), \
                    m.mock.patch.object(forge_pr, "alarm", lambda repo, ids, title, body, *a, **k: opened.append((title, body))), \
                    m.mock.patch.object(forge_pr, "fgj_api", api):
                said = m.attempt("o/r", pr, {})
            body = "".join(b for _, b in opened)
            if said != ("halted" if spent else "deferred") or ("autofix:failed", True) in labelled or not any("verdict=deferred" in b for b in posted) \
                    or len(opened) != (spent and not have) or "https://" in body or "0" * 64 in body \
                    or bool(opened and "2026-12-14T00:00:00" in row["text"]) != ("2026-12-14T00:00:00" in body):
                errs.append(f"a {row['reads']} refusal ({row['source']}), alarm {'open' if have else 'shut'}, read {said} with labels {labelled}, "
                            f"{len(posted)} row(s) and alarms {opened}, not {'halted' if spent else 'deferred'}, deferred and "
                            f"{'one clean alarm at most' if spent else 'no alarm'}")
    # A miss whose lane output quotes Yi's own credit wording is the PR's: no alarm, no halt.
    def lane(pr, **kw):
        raise m.Missed('`just lane test` failed:\nerror[E0308]: mismatched types\n   |\n318 |         402 => "out of credits",\n'
                       '   |                ^^^^^^^^^^^^^^^^ expected `u16`\nnote: REFUSED_402 holds Insufficient credits')
    m.fix, opened[:], labelled[:] = lane, [], []
    with m.mock.patch.object(forge_pr, "alarm_of", lambda *a, **k: None), m.mock.patch.object(forge_pr, "fgj_api", api), \
            m.mock.patch.object(forge_pr, "alarm", lambda repo, ids, title, body, *a, **k: opened.append((title, body))):
        said = m.attempt("o/r", pr, {})
    if said not in ("missed", "failed") or opened:
        errs.append(f"a miss quoting Yi's credit wording read {said} and opened {[t for t, _ in opened]}, not a plain miss")
    for text in ("fatal: unable to access 'https://git.example/apex/yi.git/': The requested URL returned error: 403",
                 "yi ask exited 1: openai/gpt-6.1-sol is temporarily rate-limited upstream (code 429)",
                 "the commit hook refused and printed nothing", "the fix changed nothing"):
        if pr_review.key_refused_for_spend(text):
            errs.append(f"a refusal that is no spent key read as one: {text!r}")
    return errs


def box_runs_cases(m, repo, git):
    """The box command runs BOX_RUNS alone over the stand-in `repo`, so its desktop lane, red when run, is not; a toolchain only
    the desktop lane pins, which the worker lacks, still turns it red."""
    errs, real_box = [], m.box

    def boxed_here():
        m.LACKS.clear()
        with m.mock.patch.object(m, "box", lambda root, *a: real_box(repo, *a)), m.mock.patch.object(m, "lock_job", lambda: None), \
                m.contextlib.redirect_stdout(m.io.StringIO()) as out:
            return m.cmd_box(None), out.getvalue()
    code, said = boxed_here()
    if code != 1 or "a.rs:1: narrates" not in said or "the app gate ran" in said:
        errs.append(f"the box command ran other lanes than {m.BOX_RUNS} in the worker, or not them: {code} {said[-300:]!r}")
    (repo / "desktop/rust-toolchain.toml").write_text('[toolchain]\nchannel = "9.9.9"\n')
    git("add", "-A"); git("commit", "-qm", "desktop pinned")
    code, said = boxed_here()
    if code != 1 or "`scripts/lane_needs.sh desktop` failed" not in said or "9.9.9" not in said:
        errs.append(f"a toolchain only the desktop lane pins, which the worker lacks, passed the box command: {code} {said[-300:]!r}")
    git("rm", "-q", "desktop/rust-toolchain.toml"); git("commit", "-qm", "desktop unpinned")
    return errs


# #2823's hook refusal on 2026-12-11 09:27Z, its own lines: main's own red is main_red_selfcheck's.
UNUSED_2823 = "error: function `run_daemon` is never used\n  --> crates/cli/src/shells/hosts.rs:62:8\n"
SIZE_2823 = ("FAIL file_size\n  crates/acp/src/daemon.rs: 1003 production lines, 996 at the fork; a file past 1000 may not grow, split it at a seam first\n"
             + UNUSED_2823)


def floor_selfcheck(m):
    """#2823: a merge whose file git leaves past file_size, each conflict at its longer side alone, is handed off before turn one naming
    the split; a stacked head whose parent main landed counts the parent's lines once and is told its room. A refusal the turns ran
    out on says how many the attempt spent, and one that still holds file_size is handed off, never retried a tier up."""
    errs, tmp = [], m.pathlib.Path(m.tempfile.mkdtemp(prefix="yi-autofix-floor-"))
    path = "crates/acp/src/daemon.rs"
    git = lambda *a: m.sh(tmp, "git", "-c", "user.name=t", "-c", "user.email=t@t", *a).stdout.strip()
    fns = lambda tag, n: [f"fn {tag}{i}() {{}}" for i in range(n)]

    def commit(lines, *checkout):
        if checkout:
            git("checkout", "-q", *checkout)
        (tmp / path).write_text("".join(f"{line}\n" for line in lines))
        git("add", "-A"); git("commit", "-qm", "c")
        return git("rev-parse", "HEAD")
    try:
        (tmp / path).parent.mkdir(parents=True)
        git("init", "-q", "-b", "main")
        # #2823's shape: main's two lines on top and its own arm where the PR put its arm, the PR's six lines at the end.
        base = fns("f", 993)
        fork = commit(base)
        main = commit(fns("m", 2) + base[:500] + fns("main_arm", 2) + base[501:])
        commit(base[:500] + fns("pr_arm", 2) + base[501:] + fns("p", 6), "-b", "pr", fork)
        try:
            got = m.ceilings(tmp, main, fork)
        except m.Handoff as err:
            got = str(err)
        if f"{path}: about 1002 production lines, 2 past its 1000" not in str(got) or "Split the file at a seam" not in str(got):
            errs.append(f"#2823's merge, 1002 lines with its conflict at the longer side alone, read {got!r}, not a hand-off before turn one")
        # A stacked head: main landed its parent's eight lines, which the head holds too, so git's merge counts them once.
        fork = commit(fns("g", 990), "-b", "stack-main", "main")
        main = commit(fns("g", 990) + fns("parent", 8))
        commit(fns("g", 990) + fns("parent", 8) + fns("own", 2), "-b", "stack", fork)
        try:
            got = m.ceilings(tmp, main, fork)
        except m.Handoff as err:
            got = str(err)
        if got != [(path, 1000, 1000)]:
            errs.append(f"a stacked head whose merge holds 1000 lines read {got!r}, not told its room")
        # A conflict whose side with more lines is a test item: the hook counts the other side's three production lines.
        fork = commit(fns("h", 995), "-b", "test-main", "main")
        main = commit(fns("h", 995)[:500] + fns("main_arm", 3) + fns("h", 995)[501:])
        test = ["#[cfg(test)]", "fn t() {", "    a();", "    b();", "}"]
        commit(fns("h", 995)[:500] + test + fns("h", 995)[501:], "-b", "test-pr", fork)
        if (got := m.ceilings(tmp, main, fork)) != [(path, 997, 1000)]:
            errs.append(f"a conflict whose longer side is a test item read {got!r}, not main's three production lines counted")
    finally:
        m.shutil.rmtree(tmp, ignore_errors=True)
    calls = []
    answer = lambda prompt, model, *rest: calls.append(prompt) or {"summary": "s"}
    answer.main = lambda: {}
    for refused, want in ((SIZE_2823, m.Handoff), (UNUSED_2823, m.Missed)):
        answer.used = m.Counter({m.TIERS[-1]: m.TIER_TURNS})
        try:
            m.climbed(answer, m.TIERS[-1], refused, lambda refused: "fix it", lambda said: refused, m.time.time() + 3600, who="the commit hook")
            got = "returned"
        except (m.Handoff, m.Missed) as err:
            got = err
        if calls or type(got) is not want or f"after {m.TIER_TURNS} turn(s), 0 of them at this refusal" not in str(got):
            errs.append(f"a refusal the merge's {m.TIER_TURNS} turns left unmet read {got!r} after {len(calls)} turn(s), not a {want.__name__} counting them")
    return errs


def handoff_hold_selfcheck(m, labelled):
    """#2823: a conflict fix that ends on a file_size refusal is handed off once, and the same head is not paid again when the
    queue's own `autofix` label comes back; only a person's ask tries it."""
    errs, posted, notes, calls, pr_review, forge_pr = [], [], [], [], m.pr_review, m.forge_pr
    pr = {"number": 1, "title": forge_pr.DRAFT + "t", "labels": [{"name": "autofix"}], "head": {"sha": "abc", "repo": {"full_name": "o/r"}},
          "base": {"ref": "main"}}
    api = lambda method, path, body=None, **k: method == "POST" and posted.append((body or {}).get("body", "")) or ({"id": 1} if method == "POST" else [] if "/files?" in path else {})
    adder = {"login": pr_review.BOT}

    def fixing(pr, **kw):
        calls.append(kw["kind"])
        answer = lambda prompt, model, *rest: {"summary": "s"}
        answer.main, answer.used = (lambda: {}), m.Counter({m.TIERS[-1]: m.TIER_TURNS})
        m.climbed(answer, m.TIERS[-1], SIZE_2823, lambda refused: "fix it", lambda said: SIZE_2823, m.time.time() + 3600, who="the commit hook")
    timeline = lambda number, secs: [{"type": "label", "label": {"name": "autofix"}, "body": "1", "user": adder}]
    with m.mock.patch.object(forge_pr, "fgj_api", api), m.mock.patch.object(pr_review, "comments", lambda repo, n: notes), \
            m.mock.patch.object(m, "fix", fixing), m.mock.patch.object(m, "main_fails", lambda root: {}), \
            m.mock.patch.object(m, "conflicts", lambda pr, push=False: ["crates/acp/src/daemon.rs"]), \
            m.mock.patch.object(forge_pr, "ancestor", lambda *a: False), m.mock.patch.object(m, "stale_lane", lambda *a: False), \
            m.mock.patch.object(m, "queue_builds", lambda *a: False), m.mock.patch.object(m.pr_queue, "timeline", timeline):
        labelled[:] = []
        said = m.attempt("o/r", pr, {})
        if said != "handoff" or calls != ["conflict"] or "verdict=handoff" not in "".join(posted[-1:]) or ("autofix", False) not in labelled:
            errs.append(f"#2823's spent file_size refusal read {said} after {calls} with labels {labelled}: {posted[-1][:300] if posted else 'no row'!r}")
        notes.append({"user": {"login": pr_review.BOT}, "body": posted[-1] if posted else "", "created_at": m.ISO(m.time.time() - 60)})
        if m.attempt("o/r", pr, {}) != "waiting" or len(calls) != 1:
            errs.append(f"a head handed off for file_size was fixed again on the queue's `autofix` label: {len(calls)} call(s)")
        adder["login"] = "jack"
        m.attempt("o/r", pr, {})
        if len(calls) != 2:
            errs.append("a person's `autofix` label on a handed-off head did not try it again")
    return errs


def deletion_cases(m):
    """A modify/delete conflict is decided by who deleted: the PR's deletion of a file main changed stands with no model call
    (#2596's shape), and a file main deleted that the PR edits is the model's question, its answer committed either way."""
    errs = []
    for name, pr_deletes, resolve, want in (
            ("the PR deleted what main changed", True, None, False),
            ("main deleted what the PR changed, and the model dropped the edit", False, lambda repo: (repo / "fixture.json").unlink(), False),
            ("main deleted what the PR changed, and the model kept the edit", False, lambda repo: None, True),
            ("main deleted what the PR changed, and the model ran git rm", False, lambda repo: m.sh(repo, "git", "rm", "-q", "fixture.json"), False)):
        with m.tempfile.TemporaryDirectory(prefix="yi-autofix-delete-") as tmp:
            repo, asked = m.pathlib.Path(tmp), []
            git = lambda *a: m.sh(repo, "git", "-c", "user.name=t", "-c", "user.email=t@t", *a, check=False)
            git("init", "-q", "-b", "main")
            (repo / "fixture.json").write_text('{"rows": 1}\n')
            git("add", "-A"), git("commit", "-qm", "base"), git("checkout", "-q", "-b", "topic")
            for deletes in (pr_deletes, not pr_deletes):
                if deletes:
                    git("rm", "-q", "fixture.json")
                else:
                    (repo / "fixture.json").write_text('{"rows": 2}\n')
                git("commit", "-qam", "one side"), git("checkout", "-q", "main" if git("branch", "--show-current").stdout.strip() == "topic" else "topic")
            git("update-ref", "refs/remotes/origin/main", "main")

            def answer(prompt, model, *_):
                asked.append(prompt)
                if resolve:
                    resolve(repo)
                return {"summary": "decided"}
            try:
                summary, _, touched = m.resolve_in(repo, {"number": 9, "title": "t"}, "main", answer)
                committed = git("commit", "-qm", "the fix")
            except (RuntimeError, m.Missed) as err:
                errs.append(f"{name}: {err}"[:300])
                continue
            kept = git("cat-file", "-e", "HEAD:fixture.json").returncode == 0
            said = "`fixture.json`: deleted by this pull request; main's change to it since the fork was not carried"
            fitting = not asked and said in summary if pr_deletes else len(asked) == 1 and "deleted these files, which this pull request edits" in asked[0] and "conflict markers" not in asked[0]
            if committed.returncode or kept != want or not fitting or "fixture.json" not in touched:
                errs.append(f"{name}: committed {committed.returncode == 0}, the file {'kept' if kept else 'gone'}, asked {len(asked)} time(s), "
                            f"touched {touched}: {(asked or [summary])[0][:200]!r}")
    # The model sees main's change to a kept deletion up to m.CUT_LINES, and the cut says so where it is made.
    with m.tempfile.TemporaryDirectory(prefix="yi-autofix-cut-") as tmp:
        repo = m.pathlib.Path(tmp)
        git = lambda *a: m.sh(repo, "git", "-c", "user.name=t", "-c", "user.email=t@t", *a)
        git("init", "-q", "-b", "main"), (repo / "fixture.json").write_text("{}\n"), git("add", "-A"), git("commit", "-qm", "base")
        base = git("rev-parse", "HEAD").stdout.strip()
        # A diff of one file is five header lines and the removed `{}` around the added lines: at the limit, then one past.
        for lines in (m.CUT_LINES - 6, m.CUT_LINES - 5):
            git("checkout", "-q", "-B", "main", base), (repo / "fixture.json").write_text("".join(f"{n}\n" for n in range(lines)))
            git("commit", "-qam", "grow"), git("update-ref", "refs/remotes/origin/main", "main"), git("checkout", "-q", "--detach", base)
            shown = m.main_changes(repo, "main", ["fixture.json"])
            if (f"[… kept {m.CUT_LINES} of {m.CUT_LINES + 1} lines, cut at pr_autofix.CUT_LINES" in shown) != (lines + 6 > m.CUT_LINES) or shown.count("\n+") > m.CUT_LINES:
                errs.append(f"main's {lines}-line change read {shown.count(chr(10))} line(s), the cut {'named' if '[… kept' in shown else 'unnamed'}")
    return errs
