#!/usr/bin/env python3
"""What the review and autofix bots spend, read from the sessions their `yi ask` calls wrote, and
the status line every bot comment ends with. Each comment's meta line carries the numbers too, so
the comments are the ledger: a PR's total and a day's total are sums over them, and `just pr spend`
reads the same lines. No store of its own.
"""
import collections
import datetime
import json
import math
import os
import pathlib
import subprocess
import sys
import threading
import time
from unittest import mock

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "scripts"), str(ROOT / "python/yi_sdk/src/yi_sdk/kit")]
import forge  # noqa: E402
import forge_pr  # noqa: E402
import ledger  # noqa: E402
import forge_tracking  # noqa: E402

BOT = forge_tracking.BOT
# The meta lines whose `cost=` the totals sum: a review round, a voided round, an autofix attempt.
FIELDS = ("cost", "tin", "tout", "tcache", "twrite", "calls", "turns", "secs", "models", "spends")


def skill_name(url):
    if url.startswith("yi://skills/"):
        address = url[len("yi://skills/"):]
        return address.split("/", 1)[0].split("#", 1)[0]
    if url.startswith("local://") and url.endswith("/SKILL.md"):
        return url[:-len("/SKILL.md")].rsplit("/", 1)[-1]
    return None


class Meter:
    """Usage summed over every `yi ask` call one comment's work made; safe across the threads a
    round's lenses and refuters run on."""

    def __init__(self):
        self.lock, self.started = threading.Lock(), time.monotonic()
        self.calls = self.turns = self.tin = self.tout = self.tcache = self.twrite = 0
        self.cost, self.models, self.skills, self.earlier = 0.0, set(), collections.Counter(), []

    def add_sessions(self, directory):
        """One call's session files: every assistant reply's usage, model and skill reads."""
        turns, tin, tout, tcache, twrite, cost, models = 0, 0, 0, 0, 0, 0.0, set()
        skills = collections.Counter()
        for path in pathlib.Path(directory).rglob("*.jsonl"):
            for line in path.read_text(errors="replace").splitlines():
                try:
                    entry = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if entry.get("customType") == "fetch":
                    name = skill_name(str((entry.get("data") or {}).get("url") or ""))
                    if name:
                        skills[name] += 1
                message = entry.get("message") or {}
                usage = message.get("usage") or {}
                if message.get("role") != "assistant" or not usage:
                    continue
                turns += 1
                tin += int(usage.get("input") or 0)
                tout += int(usage.get("output") or 0)
                tcache += int(usage.get("cacheRead") or 0)
                # Incident: a turn's `--tokens` limit counts cache writes, which the meter left out, so #2691's calls read as cut at
                # 64,500 tokens with under 23,000 on the ledger.
                twrite += int(usage.get("cacheWrite") or 0)
                cost += float((usage.get("cost") or {}).get("total") or 0)
                if message.get("model"):
                    models.add(message["model"])
        with self.lock:
            self.calls += 1
            self.turns, self.tin, self.tout, self.tcache = self.turns + turns, self.tin + tin, self.tout + tout, self.tcache + tcache
            self.twrite += twrite
            self.cost += cost
            self.models |= models
            self.skills += skills

    def absorb(self, fields):
        """A meta line's numbers added in, for a comment rewritten in place: its one meta line stays the ledger, and
        `spends=` keeps each attempt's own cost and time, so a day's total counts an attempt on the day it ran."""
        with self.lock:
            self.earlier = [*self.earlier, *spends(fields)]
            self.cost += cost(fields)
            for key in ("calls", "turns", "tin", "tout", "tcache", "twrite"):
                setattr(self, key, getattr(self, key) + int(fields.get(key) or 0))
            self.models |= set((fields.get("models") or "none").split(",")) - {"none"}

    def fields(self):
        own = self.cost - sum(c for c, _ in self.earlier)
        now = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
        return {"cost": f"{self.cost:.4f}", "tin": self.tin, "tout": self.tout, "tcache": self.tcache, "twrite": self.twrite,
                "calls": self.calls, "turns": self.turns, "secs": int(time.monotonic() - self.started),
                "models": ",".join(sorted(m.split("/")[-1] for m in self.models)) or "none",
                "skills": ",".join(f"{name}:{n}" for name, n in sorted(self.skills.items())) or "none",
                **({"spends": ",".join(f"{c:.4f}@{at}" for c, at in [*self.earlier, (own, now)])} if self.earlier else {})}


def spends(row):
    """(cost, ISO time) of each attempt a meta row carries: its `spends=` list, or the whole row at the comment's time."""
    pairs = [part.split("@", 1) for part in (row.get("spends") or "").split(",") if "@" in part]
    return [(cost({"cost": c}), at) for c, at in pairs] or [(cost(row), row.get("at") or "")]


def per_attempt(found):
    """The rows with one per attempt, each at its own time and cost; tokens stay on a comment's newest attempt."""
    out = []
    for row in found:
        *before, last = spends(row)
        out += [{**row, "cost": c, "at": at, "tin": 0, "tout": 0, "tcache": 0, "twrite": 0} for c, at in before] + [{**row, "cost": last[0], "at": last[1]}]
    return out


def meta(fields):
    return " ".join(f"{k}={fields[k]}" for k in FIELDS if k in fields)


def tokens(n):
    n = int(n)
    return f"{n / 1e6:.2f}M" if n >= 1e6 else f"{n / 1e3:.1f}k" if n >= 1e3 else str(n)


def duration(secs):
    secs = int(secs)
    return f"{secs // 60}m{secs % 60:02d}s" if secs >= 60 else f"{secs}s"


def status_line(meter, pr_total, day_total, what):
    """The last visible line of a bot comment: what this comment cost and where the totals stand."""
    f = meter.fields()
    return (f"<sub>{what} · {f['models'].replace(',', ', ')} · {f['calls']} call(s), {f['turns']} turn(s) · in {tokens(f['tin'])} "
            f"(cached {tokens(f['tcache'])}, cache writes {tokens(f.get('twrite') or 0)}) · out {tokens(f['tout'])} · ${float(f['cost']):.2f} · "
            f"{duration(f['secs'])} · skills read {f['skills']} · " + (f"this PR ${pr_total:.2f} · today ${day_total:.2f}</sub>"
            if pr_total is not None else "totals not read: the forge did not answer</sub>"))


def footer(repo, notes, meter, what):
    """The status line under a comment whose row must post: a totals read that did not answer leaves the totals
    out and says so, since the row above it is what the caps read."""
    try:
        return status_line(meter, *totals(repo, notes, meter), what)
    except (subprocess.TimeoutExpired, forge.Unanswered):
        return status_line(meter, None, None, what)


def authors():
    """The logins a meta line is the ledger from: the bot's, and the owner's forge login, which
    `just pr retry` writes its gate rerun rows under. A commenter who is neither is not the ledger."""
    named = os.environ.get("YI_ROUND_AUTHORS")
    if named:
        return set(named.split(","))
    me = forge.answered(forge_pr.fgj_api, "GET", "user", timeout=forge_pr.FORGE_SECS)
    if not (isinstance(me, dict) and me.get("login")):
        # Invariant: an unread login is never the bot alone: the owner's rows would go uncounted and a cap read short.
        raise forge.Unanswered(f"the forge did not say whose rows count beside {BOT}'s: {me.get('message') if isinstance(me, dict) else me}")
    return {BOT, me["login"]}


def rows(comments):
    """Every bot meta line in `comments`, as fields, with the comment's PR and time. A gate rerun row
    counts from a trusted login too, so the retry ledger is the owner's own; anyone else's is text."""
    out, allowed = [], None
    for comment in comments:
        login = (comment.get("user") or {}).get("login")
        bot = login == BOT
        for kind, fields in ledger.found(comment.get("body")):
            if not bot:
                if fields.get("verdict") != "rerun":
                    continue
                allowed = authors() if allowed is None else allowed
                if login not in allowed:
                    continue
            url = comment.get("pull_request_url") or comment.get("issue_url") or ""
            out.append({**fields, "kind": kind, "at": comment.get("created_at", ""), "id": comment.get("id", 0),
                        "pr": fields.get("pr") or url.rsplit("/", 1)[-1]})
    return out


def cost(row):
    """A row's cost, or 0 for anything unreadable: a mangled line may not sink a whole spend pass."""
    try:
        value = float(row.get("cost") or 0)
    except (TypeError, ValueError):
        return 0.0
    return value if math.isfinite(value) else 0.0


def spent(found):
    return sum(cost(row) for row in found)


def since(repo, start, timeout=forge_pr.FORGE_SECS):
    """Every comment on the repository since `start`; Unanswered when a page is no listing or a 404, each of which read as no spend before."""
    return forge_pr.every(f"repos/{repo}/issues/comments?since={start}", "the forge did not list today's comments", timeout)


def midnight():
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT00:00:00Z")


def totals(repo, pr_comments, meter, timeout=forge_pr.FORGE_SECS):
    """(this PR's bot spend, today's bot spend), each including the comment about to be posted. Invariant: the forge
    lists a comment edited today under `since=`, so only the attempts that ran today count toward today."""
    today = [r for r in per_attempt(rows(since(repo, midnight(), timeout))) if r["at"] >= midnight()]
    return spent(rows(pr_comments)) + meter.cost, spent(today) + meter.cost


def cmd_spend(args):
    """Bot spend per day, per PR and per kind, from the comments' own meta lines."""
    start = (datetime.datetime.now(datetime.timezone.utc) - datetime.timedelta(days=args.days)).strftime("%Y-%m-%dT00:00:00Z")
    found = [r for r in per_attempt(rows(since(forge_pr.repo(), start))) if r["at"] >= start]
    if not found:
        print(f"spend: no bot comment carries a cost since {start[:10]}")
        return 0
    for title, key in (("day", lambda r: r["at"][:10]), ("pr", lambda r: f"#{r['pr']}"), ("kind", lambda r: r["kind"]), ("models", lambda r: r.get("models") or "-")):
        groups = {}
        for row in found:
            groups.setdefault(key(row), []).append(row)
        print(f"{title:<12} {'cost':>9} {'comments':>9} {'in':>9} {'out':>8} {'cached':>9}")
        for name, group in sorted(groups.items()):
            sums = {k: sum(int(r.get(k) or 0) for r in group) for k in ("tin", "tout", "tcache")}
            print(f"{name:<12} {spent(group):>9.2f} {len(group):>9} {tokens(sums['tin']):>9} {tokens(sums['tout']):>8} {tokens(sums['tcache']):>9}")
        print()
    print(f"total ${spent(found):.2f} over {len(found)} costed comment(s) since {start[:10]}")
    return 0


def selfcheck():
    import tempfile, shutil
    errs = []
    tmp = pathlib.Path(tempfile.mkdtemp(prefix="yi-meter-"))
    try:
        (tmp / "a").mkdir()
        reply = lambda i, o, c, cost, model: json.dumps({"message": {"role": "assistant", "model": model, "usage": {
            "input": i, "output": o, "cacheRead": c, "cacheWrite": 4 * o, "totalTokens": i + o, "cost": {"total": cost}}}})
        (tmp / "a/s.jsonl").write_text("\n".join([json.dumps({"kind": "header"}), reply(1000, 50, 800, 0.01, "z-ai/glm-5.3-flash"),
                                                  json.dumps({"message": {"role": "user"}}), reply(2000, 70, 1900, 0.02, "z-ai/glm-5.3-flash"), "not json"]))
        meter = Meter()
        meter.add_sessions(tmp / "a")
        meter.add_sessions(tmp / "empty")
        f = meter.fields()
        if (f["calls"], f["turns"], f["tin"], f["tout"], f["tcache"], f.get("twrite"), f["cost"], f["models"]) != (2, 2, 3000, 120, 2700, 480, "0.0300", "glm-5.3-flash"):
            errs.append(f"the meter read {f}")
        old = type("Recorded", (), {"fields": lambda self: {k: v for k, v in f.items() if k != "twrite"}})()
        if "cache writes 0)" not in status_line(old, 1.0, 1.0, "round 1"):
            errs.append(f"a row recorded before cache writes were counted read {status_line(old, 1.0, 1.0, 'round 1')}")
        if "models=glm-5.3-flash" not in meta(f).split():
            errs.append(f"the meta line drops the models a comment paid for: {meta(f)}")
        if f["skills"] != "none":
            errs.append(f"a session with no read counts a skill: {f['skills']}")
        read = lambda path: json.dumps({"message": {"role": "assistant", "content": [{"type": "toolCall", "name": "read", "arguments": {"path": path}}]}})
        fetch = lambda url: json.dumps({"type": "custom", "customType": "fetch", "data": {"url": url, "hash": "deadbeef", "servedBy": "skill"}})
        (tmp / "b").mkdir()
        (tmp / "b/s.jsonl").write_text("\n".join([read("yi://skills/ghost"), fetch("yi://skills/har-api"), fetch("local:///root/.yi/skills/har/SKILL.md")]))
        (tmp / "b/t.jsonl").write_text("\n".join([read("/root/.claude/skills/missing/SKILL.md"), fetch("local:///root/.claude/skills/har-io/SKILL.md"), fetch("yi://skills/har")]))
        reads = Meter()
        reads.add_sessions(tmp / "b")
        if reads.fields()["skills"] != "har:2,har-api:1,har-io:1":
            errs.append(f"the meter's served skill reads: {reads.fields()['skills']}")
        if "skills read har:2,har-api:1,har-io:1" not in status_line(reads, 0, 0, "round"):
            errs.append("the status line does not say which skills a round read")
        line = status_line(meter, 1.234, 5.5, "round 2")
        for part in ("round 2", "glm-5.3-flash", "2 call(s), 2 turn(s)", "in 3.0k", "(cached 2.7k, cache writes 480)", "out 120", "$0.03", "this PR $1.23", "today $5.50"):
            if part not in line:
                errs.append(f"the status line lacks {part!r}: {line}")
    finally:
        shutil.rmtree(tmp)
    bot = {"user": {"login": BOT}, "created_at": "2026-10-01T10:00:00Z", "pull_request_url": "x/pulls/9"}
    found = rows([dict(bot, body="<!-- yi-round 1 -->\n<!-- yi-round-meta pr=9 sha=abc verdict=clean cost=0.2500 tin=10 -->\n"),
                  dict(bot, body="<!-- yi-autofix -->\n<!-- yi-autofix-meta pr=9 cost=0.5000 models=gpt-6.1-sol verdict=pushed -->\n"),
                  dict(bot, body="<!-- yi-round-void -->\n<!-- yi-round-void-meta pr=9 cost=0.1000 -->\n"),
                  {"user": {"login": "someone"}, "body": "<!-- yi-autofix-meta pr=9 cost=99 -->"},
                  dict(bot, body="prose that mentions <!-- yi-autofix-meta cost=7 --> later\n\n\n")])
    stranger = {"user": {"login": "someone"}, "body": "<!-- yi-autofix -->\n<!-- yi-autofix-meta pr=9 kind=gate from=abc verdict=rerun cost=99 -->"}
    owner = {"user": {"login": "jack"}, "body": "<!-- yi-autofix -->\n<!-- yi-autofix-meta pr=9 kind=gate from=abc verdict=rerun -->"}
    with mock.patch.dict(os.environ, {"YI_ROUND_AUTHORS": "jack"}):
        if rows([stranger]) != []:
            errs.append("a stranger's rerun row is the ledger: any login that can comment retires the head's retries")
        if [r["verdict"] for r in rows([owner])] != ["rerun"]:
            errs.append("the owner's own rerun row is the retry ledger and was dropped")
    try:
        mangled = cost({"cost": "cheap"})
    except (TypeError, ValueError):
        errs.append("a mangled cost raises out of a spend total instead of counting nothing")
    else:
        if mangled != 0.0:
            errs.append(f"a mangled cost counted as {mangled}")
    if [r.get("models") for r in found] != [None, "gpt-6.1-sol", None]:
        errs.append("the models a comment's cost went to are not read back")
    if round(spent(found), 4) != 0.85 or [r["kind"] for r in found] != ["yi-round", "yi-autofix", "yi-round-void"]:
        errs.append(f"the ledger read {found}: only the bot's own meta lines, at the top, count")
    # #2074's round 2 ($0.0534, 11-07) finished in place on 11-08 for $0.0200: the forge lists it under 11-08's `since=`.
    first = dict(bot, created_at="2026-11-07T21:27:29Z", body="<!-- yi-round 2 -->\n<!-- yi-round-meta pr=9 sha=abc verdict=partial cost=0.0534 twrite=700 -->\n")
    finishing = Meter()
    finishing.absorb(rows([first])[0])
    if finishing.fields()["twrite"] != 700 or "cache writes 700)" not in status_line(finishing, 1.0, 1.0, "round 2"):
        errs.append(f"an attempt finished in place lost the earlier attempt's cache writes: {finishing.fields()}")
    finishing.cost += 0.02
    edited = dict(first, body=f"<!-- yi-round 2 -->\n<!-- yi-round-meta pr=9 sha=abc verdict=clean {meta(finishing.fields())} -->\n")
    day = sys.modules[__name__]
    with mock.patch.object(day, "since", lambda repo, start, timeout=None: [edited]), mock.patch.object(day, "midnight", lambda: "2026-11-08T00:00:00Z"):
        pr_total, day_total = totals("o/r", [edited], Meter())
    if (round(pr_total, 4), round(day_total, 4)) != (0.0734, 0.02):
        errs.append(f"an attempt finished in place moved the earlier attempt's spend to its own day: PR {pr_total:.4f}, day {day_total:.4f}")
    if [(r["cost"], r["at"]) for r in per_attempt(rows([first]))] != [(0.0534, "2026-11-07T21:27:29Z")]:
        errs.append("a meta line from before `spends=` no longer counts on its comment's day")
    if tokens(1_234_567) != "1.23M" or duration(492) != "8m12s":
        errs.append("the units misprint")
    # An unread login never shrinks the authors to the bot's alone, and an unread total never stops the row's comment.
    for unread in (lambda method, path, payload=None, timeout=None: (_ for _ in ()).throw(subprocess.TimeoutExpired("fgj", timeout)),
                   lambda method, path, payload=None, timeout=None: {"message": "401 token is required"}):
        with mock.patch.object(forge_pr, "fgj_api", unread), mock.patch.dict(os.environ, {"YI_ROUND_AUTHORS": ""}):
            try:
                errs.append(f"an unread login read as the authors {authors()}")
            except forge.Unanswered as err:
                if "401" not in str(err) and "no answer" not in str(err):
                    errs.append(f"an unread login said {err}")
    slow = lambda repo, start, timeout=None: (_ for _ in ()).throw(subprocess.TimeoutExpired("fgj", timeout))
    with mock.patch.object(day, "since", slow):
        line = footer("o/r", [edited], Meter(), "autofix")
    if not line.endswith("totals not read: the forge did not answer</sub>"):
        errs.append(f"an unread total gave the footer {line!r}")
    # A day's comments the forge refused to list are no spend read, never a spend of nothing.
    with mock.patch.object(forge_pr, "fgj_api", lambda *a, **k: {"message": "database is locked"}):
        try:
            errs.append(f"a refused listing of today's comments read as {since('o/r', '2026-11-30T00:00:00Z')}")
        except forge.Unanswered:
            pass
    if errs:
        print("FAIL bot_meter selfcheck")
        for err in errs:
            print(f"  {err}")
        return 1
    print("ok   bot_meter selfcheck")
    return 0


if __name__ == "__main__":
    if "--selfcheck" in sys.argv[1:]:
        with forge.watched(), forge.sealed():
            code = selfcheck()
        sys.exit(code)
    sys.exit(print("use `just pr spend`", file=sys.stderr) or 2)
