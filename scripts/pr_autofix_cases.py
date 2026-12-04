"""The autofixer's loop and day-report cases, which `pr_autofix.py --selfcheck` runs: each takes the pr_autofix module
`m` it was run from, so a stand-in patched onto that module is the one the fix flow calls."""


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
