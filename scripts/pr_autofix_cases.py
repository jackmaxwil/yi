"""The autofixer's loop, gate, tier and day-report cases, which `pr_autofix.py --selfcheck` runs: each takes the pr_autofix
module `m` it was run from, so a stand-in patched onto that module is the one the fix flow calls."""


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

        def writes(listed, cwd, model, prompt):
            for n in listed:
                (cwd / f"f{n}.txt").write_text("fixed\n")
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
                      ([dict(edit[0], section="Why needed", old="It is needed.", new="It is still needed.")], True)):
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
        # A slow lane retries the next pass, then an hour after, doubling.
        rows = lambda ago, k: [{"user": {"login": m.pr_review.BOT}, "created_at": m.ISO(m.time.time() - ago - i), "body": m.render(
            7, {"kind": "gate", "from": "a" * 12, "stop": "slow"}, "slow", "s")} for i in range(k)]
        for ago, k, waits in ((0, 1, False), (1800, 2, True), (3700, 2, False), (3 * 3600, 4, True), (4 * 3600 + 60, 4, False)):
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
    rows = [("pushed", 0, ""), ("pushed", 60, ""), ("missed", 120, "the commit hook still refuses after 9 turn(s)"),
            ("failed", 3 * 86400, "`just lane test` failed:\n  FAIL t::bug"), ("missed", 9 * 86400, "the commit hook refused")]
    notes = [{"user": {"login": m.pr_review.BOT}, "created_at": m.ISO(now - ago), "body": m.render(1, {"kind": "gate", "from": "a", "to": "b", "files": 1,
              "model": "none", "tier": "none", "summary": "s", "retry": "r"}, verdict, why)} for verdict, ago, why in rows]
    text = m.report_text(notes, now)
    for want in ("Today: 1 missed, 2 pushed", "2 of 4 fixer rows ended missed or failed, a fail rate of 50.0%", "By class of reason: hook 1, lanes 1"):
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
