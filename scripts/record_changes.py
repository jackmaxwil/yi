#!/usr/bin/env python3
"""Record landed change files into the views main keeps: the version, the changelog, the decision log.

    record_changes.py               record every unstamped file in docs/changes, in landing order
    record_changes.py --dry-run     print the plan and write nothing
    record_changes.py --backfill    also record a backlog: files that landed before any was recorded
    record_changes.py --drift       exit 1 when more than 10 files, or one over 3 days old, wait unrecorded
    record_changes.py --selfcheck   run the recorder over real change files in a scratch repo

Per file, in the order main's first-parent history added them (name order within one commit): the
minor version in docs/ARCHITECTURE.md goes up by one, its CHANGELOG row goes on top, each `decision:`
becomes the next D-row with its ADR and index line, each `fixes:` id is listed at that version in
docs/known-fixes.json, which `yi stats --by failures` reads, and the file is stamped `version:` and
`decisions:`, which check_changes.py refuses a branch to write. A stamped file is never recorded again.
A changelog past the blob cap sends its oldest rows to a new docs/archive/changelog-<lo>-to-<hi>.md.
"""
import datetime, json, os, pathlib, re, shutil, subprocess, sys, tempfile

ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ROOT / "scripts"), str(ROOT / "scripts/guardrails")]
import adr
from _common import BLOB_ALLOW as ALLOW, BLOB_CAP as CAP, may_skip, row_key, table_rows
from check_changes import DECISIONS, DIR, FIXES, VERSION, apply_ledger, changelog_rows, parse, table

ARCH, LOG, INDEX = "docs/ARCHITECTURE.md", "docs/CHANGELOG.md", "docs/solutions/README.md"
LOG_HEADER = "| ver | date | change |"
ROW_ID = re.compile(r"^\| D(\d+) \|")
LIVE = CAP * 3 // 4
SLACK = 1000


def git(root, *args):
    done = subprocess.run(("git", "-C", str(root)) + args, capture_output=True, text=True, check=False)
    if done.returncode:
        sys.exit(f"record: git {' '.join(args)}: {done.stderr.strip()}")
    return done.stdout


def landed(root, rev):
    """{name: (position, date)}: the first-parent commit on `rev` that added each change file."""
    out, date = {}, None
    log = git(root, "log", "--first-parent", "--reverse", "--diff-filter=A", "--no-renames", "--name-only",
              "--format=@%cs", rev, "--", DIR)
    for line in log.splitlines():
        if line.startswith("@"):
            date = line[1:]
        elif line.strip():
            out.setdefault(pathlib.PurePath(line).name, (len(out), date))
    return out


def state(root, rev=None):
    """(views, change files as (name, text)) from the working tree, or from `rev`'s tree."""
    if rev is None:
        read = lambda path: (root / path).read_text()
        names = sorted(p.name for p in (root / DIR).glob("*.md"))
    else:
        read = lambda path: git(root, "show", f"{rev}:{path}")
        names = sorted(git(root, "ls-tree", "--name-only", f"{rev}:{DIR}").split())
    listed = (root / FIXES).is_file() if rev is None else git(root, "ls-tree", "--name-only", rev, "--", FIXES).strip()
    return {p: read(p) for p in (ARCH, LOG, INDEX, *([FIXES] if listed else []))}, [(n, read(f"{DIR}/{n}")) for n in names]


def pending(root, rev, changes):
    """The unstamped files as (name, text, date), oldest landing first; an unlanded file goes last."""
    order = landed(root, rev)
    todo = [(n, t) for n, t in changes if "version" not in parse(t)[0]]
    todo.sort(key=lambda nt: (order.get(nt[0], (len(order),))[0], nt[0]))
    return [(n, t, order[n][1] if n in order else n[:10]) for n, t in todo]


def insert_row(text, header, row):
    """A row on top of the table under `header`, below its `|---|` line: both tables run newest first."""
    lines = text.split("\n")
    at = next((i for i, line in enumerate(lines) if line.startswith(header)), None)
    if at is None:
        sys.exit(f"record: no table headed {header!r}")
    lines.insert(at + 2, row)
    return "\n".join(lines)


def stamp(text, version, numbers):
    head = f"---\nversion: {version}\n" + (f"decisions: {', '.join(numbers)}\n" if numbers else "")
    return head + text.removeprefix("---\n")


def last_id(arch):
    return max((int(m.group(1)) for row in table(arch, DECISIONS) if (m := ROW_ID.match(row))), default=0)


def shrink(log, keep=None):
    """(log, {path: text}): archive a changelog past the cap, keeping the newest rows that fit LIVE.
    `keep` pins the live-row count when validating an earlier archive; an unfit log is returned as is."""
    if len(log.encode()) <= CAP:
        return log, {}
    lines = log.split("\n")
    first = next((i for i, line in enumerate(lines) if line.startswith(LOG_HEADER)), None)
    if first is None:
        return log, {}
    first += 2
    end = first
    while end < len(lines) and lines[end].startswith("|"):
        end += 1
    rows, size = lines[first:end], len(log.encode())
    fit = keep is None
    keep = end - first if fit else min(max(keep, 1), end - first)
    while fit and keep > 1 and size > LIVE:
        keep -= 1
        size -= len(rows[keep].encode()) + 1
    old = rows[keep:]
    if not old:
        return log, {}
    chunks, cur, used = [], [], 0
    for row in reversed(old):
        if cur and used + len(row.encode()) + 1 > CAP - SLACK:
            chunks.append(cur[::-1])
            cur, used = [], 0
        cur.append(row)
        used += len(row.encode()) + 1
    chunks.append(cur[::-1])
    files, pointers = {}, []
    for chunk in reversed(chunks):
        hi, lo = (row.split(" | ")[0][2:] for row in (chunk[0], chunk[-1]))
        path = f"docs/archive/changelog-{lo}-to-{hi}.md"
        pointers.append(f"Rows for {hi} back to {lo} live in [{path[5:]}]({path[5:]}).")
        head = (f"# Changelog archive: {lo} to {hi}\n\nRows of [../CHANGELOG.md](../CHANGELOG.md), moved here verbatim so the\n"
                f"live file stays under the committed-blob cap. Newest first, as there.\n\n{LOG_HEADER}\n|---|---|---|\n")
        files[path] = head + "\n".join(chunk) + "\n"
    tail = lines[end:] if lines[end:end + 1] == [""] else [""] + lines[end:]
    shrunk = "\n".join(lines[:first] + rows[:keep] + tail[:1] + pointers + [""] + tail[1:])
    if any(len(t.encode()) > CAP for t in [shrunk, *files.values()]):
        return log, {}
    return shrunk, files


def archive_cases():
    """The shrink at its cap and its cap plus one, and the logs it must leave alone."""
    row = lambda n, pad: f"| 0.{n}.0 | 2026-09-01 | {'x' * pad} |"
    build = lambda rows: "# Changelog\n\n" + f"{LOG_HEADER}\n|---|---|---|\n" + "\n".join(rows) + "\n\nOlder rows: [a](a).\n"
    rows = [row(n, 9000) for n in range(60, 0, -1)]
    full = build(rows)
    fit = build([row(1, CAP - len(build([row(1, 0)]).encode()))])
    bad = []
    if len(fit.encode()) != CAP or shrink(fit) != (fit, {}):
        bad.append(f"a changelog of {len(fit.encode())} bytes, the cap itself, was archived")
    log, files = shrink(full)
    (path, text), = files.items() if len(files) == 1 else ((None, ""),)
    kept = [line for line in log.splitlines() if line.startswith("| 0.")]
    moved = [line for line in text.splitlines() if line.startswith("| 0.")]
    if len(log.encode()) > LIVE + 1000 or kept + moved != rows or not kept or not moved:
        bad.append(f"a changelog of {len(full.encode())} bytes became {len(log.encode())} bytes, {len(kept)} rows kept and {len(moved)} archived, not the same rows in order under {LIVE}")
    if path != f"docs/archive/changelog-0.1.0-to-0.{60 - len(kept)}.0.md" or f"live in [{path[5:]}]({path[5:]})." not in log or "Older rows: [a](a)." not in log:
        bad.append(f"the archive is {path}, or the live file does not point at it: {log[-300:]!r}")
    if shrink(log) != (log, {}):
        bad.append("an archived changelog was archived again")
    log, files = shrink(build([row(n, 9000) for n in range(120, 0, -1)]))
    if len(files) < 2 or any(len(t.encode()) > CAP for t in [log, *files.values()]):
        bad.append(f"a changelog past {CAP + LIVE} bytes left {len(files)} archive file(s) of {[len(t.encode()) for t in files.values()]} bytes")
    big = build([row(1, CAP)])
    if shrink(big) != (big, {}):
        bad.append("a changelog no archive could bring under the cap was cut")
    return bad


def record(views, todo):
    """(views, writes, plan, {number: who gets it}) after recording `todo` in order. Pure."""
    arch, log, index = views[ARCH], views[LOG], views[INDEX]
    writes, plan, given = {}, [], {}
    fixes = json.loads(views.get(FIXES, "{}"))
    for name, text, date in todo:
        fields = parse(text)[0]
        major, minor, _ = VERSION.search(arch).group(1).split(".")
        version = f"{major}.{int(minor) + 1}.0"
        arch = re.sub(r"^(version:\s*)\S+", lambda m: m.group(1) + version, arch, count=1, flags=re.M)
        last, numbers = last_id(arch), []
        for offset, value in enumerate(fields["decision"], 1):
            number, cells = last + offset, [cell.strip() for cell in value.split("|")]
            numbers.append(f"D{number}")
            given[number] = f"{name}: {adr.title_of(cells[0])}"
            arch = insert_row(arch, DECISIONS, f"| D{number} | {' | '.join(cells)} |")
            writes[f"docs/solutions/adr/d{number}.md"] = adr.render(number, *cells)
            index = adr.index_lines(index, number, adr.title_of(cells[0])) or index
        for op, cells in fields["ledger"]:
            arch, errs = apply_ledger(arch, [(op, cells)])
            if errs:
                # Invariant: a landed file never wedges the recorder, and its text is not lost.
                kept = {"ledger~": cells[-1], "ledger=": cells[-1]}.get(op)
                arch = apply_ledger(arch, [("ledger+", [cells[0], kept])])[0] if kept else arch
                plan.append(f"record: {name}: ledger line not applied: {errs[0]}")
        # A failure that came back is fixed at the later version; an older build that has it is still behind.
        fixes |= dict.fromkeys(fields["fixes"], version)
        cited = [", ".join(numbers)] if numbers else []
        cited += [fields["issue"]] if fields.get("issue") and fields["issue"] not in fields["body"] else []
        prose = re.sub(r"(?<!\\)\|", r"\\|", fields["body"]) + (f" ({'; '.join(cited)})" if cited else "")
        log = insert_row(log, LOG_HEADER, f"| {version} | {date} | {prose} |")
        writes[f"{DIR}/{name}"] = stamp(text, version, numbers)
        plan.append(f"{name} -> {version}, {len(numbers)} decision(s){': ' + ', '.join(numbers) if numbers else ''}")
    log, archived = shrink(log)
    writes.update(archived)
    if fixes != json.loads(views.get(FIXES, "{}")):
        writes[FIXES] = json.dumps(fixes, indent=1, sort_keys=True) + "\n"
    return {ARCH: arch, LOG: log, INDEX: index}, writes, plan, given


def expected_at(root, rev):
    """Every path the recorder would write from `rev`'s tree, with its text; empty when nothing is pending."""
    views, changes = state(root, rev)
    todo = pending(root, rev, changes)
    views, writes, _, _ = record(views, todo)
    return {**views, **writes} if todo or writes else {}


def archived_at(root, rev, keep):
    """The exact archive-only diff from `rev`, retaining `keep` live rows."""
    views, _ = state(root, rev)
    views[LOG], writes = shrink(views[LOG], keep)
    return {**views, **writes} if writes else {}


def ahead(root, last, given):
    """Incident: docs and comments hand-claimed D342 and up before any was numbered, and a backfill
    gives those numbers to other decisions; each claim is named beside who this run gives it to."""
    found = subprocess.run(("git", "-C", str(root), "grep", "-n", "-w", "-E", "D[0-9]+", "--", "docs/*.md", "crates/*.rs"),
                           capture_output=True, text=True, check=False).stdout
    sites = {}
    for line in found.splitlines():
        path, number, text = line.split(":", 2)
        for m in re.finditer(r"\bD(\d+)\b", text):
            if int(m.group(1)) > last:
                sites.setdefault(int(m.group(1)), []).append(f"{path}:{number}")
    return [f"record: D{n} is already cited at {', '.join(sorted(set(at)))}; this run gives it to "
            f"{given.get(n, 'no decision')}" for n, at in sorted(sites.items())]


# Incident: the record job never ran, so 271 change files landed unrecorded and the version, the
# changelog and the decision log sat four weeks behind main before a release found it.
DRIFT_FILES, DRIFT_DAYS, DRIFT_CHECKS = 10, 3, ("count", "age")


def drift(todo, today, backlog, off=""):
    """The unrecorded pile past a cap, each error naming the count, the oldest file and the clearing command."""
    if not todo:
        return []
    name, _, date = todo[0]
    days = (today - datetime.date.fromisoformat(date)).days
    clear = "run: python3 scripts/record_changes.py" + (" --backfill" if backlog else "")
    errs = []
    if len(todo) > DRIFT_FILES and off != "count":
        errs.append(f"record: {len(todo)} change files wait unrecorded, past the cap of {DRIFT_FILES}; the oldest is {name}; {clear}")
    if days > DRIFT_DAYS and off != "age":
        errs.append(f"record: {name}, the oldest of {len(todo)} unrecorded change files, landed {date}, "
                    f"{days} days ago, past the cap of {DRIFT_DAYS}; {clear}")
    return errs


def drift_cases(off=""):
    """Each refusal the drift guard owes, at its cap plus one, and a pile at both caps it lets pass."""
    today = datetime.date(2026, 10, 28)
    files = lambda n, date: [(f"2026-10-{i + 1:02d}-x.md", "", date) for i in range(n)]
    bad = []
    count = drift(files(DRIFT_FILES + 1, "2026-10-28"), today, False, off)
    if not any("11 change files" in e and "2026-10-01-x.md" in e and "scripts/record_changes.py" in e for e in count):
        bad.append(f"eleven fresh files were not refused by count: {count}")
    age = drift(files(1, "2026-10-24"), today, True, off)
    if not any("4 days ago" in e and "2026-10-01-x.md" in e and "--backfill" in e for e in age):
        bad.append(f"one file four days old was not refused by age: {age}")
    if drift(files(DRIFT_FILES, "2026-10-25"), today, False, off) or drift([], today, False, off):
        bad.append("a pile at both caps, or no pile, was refused")
    return bad


def main(argv, root=ROOT):
    if set(argv) - {"--dry-run", "--backfill", "--drift"}:
        print("usage: record_changes.py [--dry-run] [--backfill] | --drift | --selfcheck", file=sys.stderr)
        return 2
    views, changes = state(root)
    todo = pending(root, "HEAD", changes)
    if "--drift" in argv:
        errs = drift(todo, datetime.date.today(), len(todo) == len(changes))
        print("\n".join(errs) or f"record: {len(todo)} change file(s) unrecorded, within {DRIFT_FILES} files and {DRIFT_DAYS} days")
        return 1 if errs else 0
    if not todo and not shrink(views[LOG])[1]:
        print("record: nothing to record")
        return 0
    if len(todo) == len(changes) and "--backfill" not in argv:
        print(f"record: no change file was ever recorded, so these {len(todo)} are a backlog; --backfill records them")
        return 1
    new, writes, plan, given = record(views, todo)
    print("\n".join(plan))
    for path in (ARCH, LOG, INDEX):
        print(f"record: {path} {len(views[path].encode())} -> {len(new[path].encode())} bytes")
    print("\n".join(ahead(root, last_id(views[ARCH]), given)) or "record: no D-number is cited ahead of the table")
    allow = set((root / ALLOW).read_text().split()) if (root / ALLOW).is_file() else set()
    over = [f"record: {p} would be {len(t.encode())} bytes, past blob_size's {CAP}; split it or allowlist it in a Ratchet commit first"
            for p, t in {**new, **writes}.items() if len(t.encode()) > CAP and p not in allow]
    if over:
        print("\n".join(over) + "\nrecord: refused, nothing written")
        return 1
    if "--dry-run" in argv:
        print(f"record: dry run, {len(todo)} file(s) planned, nothing written")
        return 0
    views = new
    for path, text in {**views, **writes}.items():
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        (root / path).write_text(text)
    print("\n".join(f"record: {p} archived, {len(t.encode())} bytes" for p, t in writes.items() if p.startswith("docs/archive/")))
    print(f"record: {len(todo)} file(s) recorded, version {VERSION.search(views[ARCH]).group(1)}")
    return 0


# The fixture: main at plan time. Twelve real change files whose landing order is not their name order.
PIN = "9ae80aabaa94302c1e499a932cc53084d5a7f69c"
BACKLOG = {  # name -> (version, decisions) as main landed them
    "2026-10-01-change-files.md": ("0.526.0", ["D342"]),
    "2026-10-01-review-scope.md": ("0.527.0", ["D343"]),
    "2026-10-01-family-caps-128.md": ("0.528.0", ["D344"]),
    "2026-10-01-wall-on-the-host.md": ("0.529.0", ["D345", "D346", "D347"]),
    "2026-10-01-host-text-never-user.md": ("0.530.0", ["D348"]),
    "2026-10-01-yi-agent-plan-tool.md": ("0.531.0", []),
    "2026-10-01-acp-close-cancels.md": ("0.532.0", []),
    "2026-10-03-sidecar-with-serve.md": ("0.533.0", ["D349"]),
    "2026-10-03-sandbox-failure-text.md": ("0.534.0", []),
    "2026-10-01-autofix-review-rounds.md": ("0.535.0", ["D350"]),
}
LATER = {"2026-10-03-unlink-through-judged-dir.md": ("0.536.0", ["D351"]),
         "2026-10-03-keys-outside-token-stores.md": ("0.537.0", ["D352"])}


def verify(tmp, recorded, bad):
    """The stamps, the version, and both tables' top rows against `recorded`, newest first."""
    views = {p: (tmp / p).read_text() for p in (ARCH, LOG, INDEX)}
    lines = views[LOG].splitlines()
    if not lines[lines.index(LOG_HEADER) + 1].startswith("|---"):
        bad.append(f"the changelog header is followed by {lines[lines.index(LOG_HEADER) + 1][:40]!r}, not its |---| line")
    for name, (version, numbers) in recorded.items():
        fields = parse((tmp / DIR / name).read_text())[0]
        if (fields.get("version"), fields.get("decisions")) != (version, ", ".join(numbers) or None):
            bad.append(f"{name} stamped {fields.get('version')} {fields.get('decisions')}, not {version} {numbers}")
        row = next((line for line in lines if line.startswith(f"| {version} |")), "")
        cells = [cell.strip() for cell in re.split(r"(?<!\\)\|", row)][1:-1]
        prose = cells[2].replace("\\|", "|") if len(cells) == 3 else ""
        cites = f"({', '.join(numbers)}" if numbers else ""
        if not prose.startswith(fields["body"]) or cites not in prose[len(fields["body"]):] or fields.get("issue", "") not in prose:
            bad.append(f"{version}'s row is {len(cells)} cells, prose {prose[-60:]!r}: not {name}'s body citing {cites} {fields.get('issue')}")
    newest = sorted(recorded.values(), reverse=True)
    rows = [line.split(" | ")[:2] for line in changelog_rows(views[LOG])]
    if [v[2:] for v, _ in rows[:len(newest)]] != [v for v, _ in newest] or VERSION.search(views[ARCH]).group(1) != newest[0][0]:
        bad.append(f"version {VERSION.search(views[ARCH]).group(1)}, changelog rows {rows[:len(newest)]}: not {newest[0][0]} newest first")
    ids = [f"D{m.group(1)}" for row in table(views[ARCH], DECISIONS) if (m := ROW_ID.match(row))]
    want = sorted((d for _, ns in recorded.values() for d in ns), key=lambda d: -int(d[1:]))
    if ids[:len(want)] != want:
        bad.append(f"decision rows run {ids[:len(want)]}, not {want}")
    return views, dict((v[2:], d) for v, d in rows)


def ledger_selfcheck(tmp, sh, run, gate, bad):
    """Two files on one row record in landing order, and a stale `~` keeps its text."""
    rows = table_rows((tmp / ARCH).read_text(), "Feature ledger")
    key, first = row_key(rows[0]), rows[0]

    def refuses(why, *needles):
        out = gate()
        if not out.returncode or not any(needle in out.stdout for needle in needles):
            bad.append(f"{why} read {out.returncode}: {out.stdout[-200:]!r}")

    sh("checkout", "-q", "main")

    for name, line, day in ((f"2026-10-11-b.md", f"ledger+: {key} | clause from b", "2026-10-11"),
                            (f"2026-10-12-a.md", f"ledger+: {key} | clause from a", "2026-10-12"),
                            (f"2026-10-13-c.md", f"ledger~: {key} | text no row holds | kept from c", "2026-10-13")):
        (tmp / DIR / name).write_text(f"---\n{line}\n---\nProse {name}.\n")
        sh("add", "-A")
        sh("commit", "-q", "-m", name, date=day)
    sh("checkout", "-q", "-b", "lines")
    done = run("scripts/record_changes.py")
    want = f"{first[:-2]}; clause from b; clause from a; kept from c |"
    now = table_rows((tmp / ARCH).read_text(), "Feature ledger")[0]
    if done.returncode or now != want or "2026-10-13-c.md: ledger line not applied:" not in done.stdout:
        bad.append(f"three lines on one row exited {done.returncode}, read {now[-90:]!r}: {done.stdout[-200:]!r}")
    sh("checkout", "-q", "-f", "main")
    sh("clean", "-fdq", DIR)
    (tmp / DIR / "2026-10-13-fix.md").write_text("---\nfixes: held/a4b7ba5fb562\n---\nProse.\n")
    sh("add", "-A")
    sh("commit", "-q", "-m", "fix", date="2026-10-13")
    run("scripts/record_changes.py")
    listed, version = (tmp / FIXES).read_text() if (tmp / FIXES).is_file() else "", VERSION.search((tmp / ARCH).read_text()).group(1)
    if f'"held/a4b7ba5fb562": "{version}"' not in listed:
        bad.append(f"a fixes: line landed at {version} and the list reads {listed!r}")
    sh("checkout", "-q", "-f", "main")
    sh("clean", "-fdq", DIR, FIXES)
    sh("reset", "-q", "--hard", "HEAD^")
    keys = [row_key(row) for row in rows]
    (tmp / "docs/ledger-journeys.txt").write_text("".join(f"{k} | `t::t`\n" for k in keys))
    (tmp / DIR / "2026-10-14-new.md").write_text("---\nledger=: fresh | 1 | core | H | L | n\n---\nProse.\n")
    journeys = lambda: run("scripts/guardrails/check_ledger_journeys.py").stdout
    if "row `fresh` names no journey test" not in journeys():
        bad.append("a pending new row with no journey line was not refused")
    with open(tmp / "docs/ledger-journeys.txt", "a") as f:
        f.write("fresh | `t::fresh`\n")
    if "fresh" in journeys():
        bad.append("a journey line for a pending new row was refused as stale")
    sh("add", "-A")
    sh("commit", "-q", "-m", "fresh", date="2026-10-14")
    run("scripts/record_changes.py")
    sh("add", "-A")
    sh("commit", "-q", "-m", "record lines")
    sh("checkout", "-q", "-b", "old-edit")
    arch = (tmp / ARCH).read_text()
    (tmp / ARCH).write_text(arch.replace("clause from b", "clause edited"))
    sh("commit", "-qam", "old edit", date="2026-10-20")
    refuses("an older direct edit", "ledger~:", "ledger+:")
    sh("checkout", "-q", "-f", "main")
    (tmp / DIR / "2026-10-15-landed.md").write_text("---\nledger=: landed | 1 | core | H | L | n\n---\nProse.\n")
    sh("add", "-A")
    sh("commit", "-q", "-m", "landed, recorder not yet run", date="2026-10-15")
    sh("checkout", "-q", "-b", "pending-lines")
    (tmp / DIR / "2026-10-16-new.md").write_text(f"---\nledger=: counted | 1 | core | H | L | n\nledger~: {key} | text no row holds | x\n---\nProse.\n")
    sh("add", "-A")
    sh("commit", "-q", "-m", "pending", date="2026-10-16")
    refuses("a pending line that does not apply", "2026-10-16-new.md: ledger~:")
    probe = "import sys; sys.path[:0] = ['scripts', 'scripts/guardrails']; import check_pr_metadata as m; print(*(m.row_key(r) for r in m.measure()[0][0]))"
    measured = run("-c", probe)
    if measured.stdout.split() != ["counted"]:
        bad.append(f"measure read this branch's new row as {measured.stdout!r}: {measured.stderr[-300:]!r}")
    sh("checkout", "-q", "-f", "main")
    sh("reset", "-q", "--hard", "HEAD^")


def selfcheck():
    if subprocess.run(("git", "-C", str(ROOT), "cat-file", "-e", PIN), capture_output=True).returncode:
        if may_skip():
            print("skip record history selfcheck (public mirror omits source commits; run in unfiltered source checkout)")
            return 0
        print(f"FAIL record selfcheck\n  the fixture commit {PIN[:9]} is missing; fetch main's full history")
        return 1
    real = landed(ROOT, PIN)
    tmp = pathlib.Path(tempfile.mkdtemp(prefix="yi-record-"))
    bad = archive_cases() + drift_cases() + [f"the drift selfcheck passes with the {c} check off, so it refutes nothing"
                           for c in DRIFT_CHECKS if not drift_cases(c)]
    # Incident: CI writes bytecode, so the scratch repo showed __pycache__ as untracked and every clean-tree check failed.
    run = lambda *a: subprocess.run((sys.executable, "-B") + a, cwd=tmp, capture_output=True, text=True)
    status = lambda: git(tmp, "status", "--porcelain")
    gate = lambda: run("scripts/guardrails/check_changes.py")

    def sh(*args, date="2026-09-30"):
        at = {"GIT_COMMITTER_DATE": f"{date}T12:00:00", "GIT_AUTHOR_DATE": f"{date}T12:00:00"}
        subprocess.run(("git", "-C", str(tmp), "-c", "user.name=t", "-c", "user.email=t@t") + args,
                       check=True, capture_output=True, env={**os.environ, **at})

    def land(names):
        for name in sorted(names, key=lambda n: real[n][0]):
            (tmp / DIR / name).write_text(git(ROOT, "show", f"{PIN}:{DIR}/{name}"))
            sh("add", f"{DIR}/{name}")
            sh("commit", "-q", "-m", name, date=real[name][1])

    def judged(edits, want):
        """Each edit on top of HEAD, alone: check_changes must exit `want`, and the tree is put back."""
        for path, old, new, why in edits:
            target = tmp / path
            before = target.read_text() if target.exists() else None
            target.write_text(new if before is None else before.replace(old, new, 1))
            if before is None:
                sh("add", "-N", path)
            if gate().returncode != want:
                bad.append(f"check_changes {'accepted' if want else 'refused'} {why}")
            if before is None:
                sh("rm", "-q", "--cached", path)
            target.unlink() if before is None else target.write_text(before)

    try:
        shutil.copytree(ROOT / "scripts/guardrails", tmp / "scripts/guardrails", ignore=shutil.ignore_patterns("baselines", "__pycache__"))
        shutil.copytree(ROOT / "python/yi_sdk/src/yi_sdk/kit", tmp / "python/yi_sdk/src/yi_sdk/kit", ignore=shutil.ignore_patterns("__pycache__"))
        for script in ("record_changes.py", "adr.py", "pr_body.py", "forge_tracking.py", "forgejo_pr_comment.py"):
            shutil.copy(ROOT / "scripts" / script, tmp / "scripts" / script)
        for path in (ARCH, LOG, INDEX):
            (tmp / path).parent.mkdir(parents=True, exist_ok=True)
            (tmp / path).write_text(git(ROOT, "show", f"{PIN}:{path}"))
        (tmp / DIR).mkdir()
        sh("init", "-q", "-b", "main")
        sh("add", "-A")
        sh("commit", "-q", "-m", "seed")
        land(BACKLOG)
        refused = run("scripts/record_changes.py")
        if refused.returncode != 1 or status():
            bad.append(f"a backlog without --backfill exited {refused.returncode}, status {status()!r}")
        drifted = run("scripts/record_changes.py", "--drift")
        oldest = f"{min(BACKLOG, key=lambda n: real[n][0])}, the oldest of {len(BACKLOG)} unrecorded change files"
        if drifted.returncode != 1 or oldest not in drifted.stdout or "record_changes.py --backfill" not in drifted.stdout or status():
            bad.append(f"--drift over a backlog that landed weeks ago exited {drifted.returncode}: {drifted.stdout[-200:]!r}")
        typo = run("scripts/record_changes.py", "--dryrun", "--backfill")
        if typo.returncode != 2 or status():
            bad.append(f"a mistyped --dry-run beside --backfill exited {typo.returncode}, status {status()[:80]!r}")
        dry = run("scripts/record_changes.py", "--dry-run", "--backfill")
        planned = [line for line in dry.stdout.splitlines() if " decision(s)" in line]
        if dry.returncode or status() or len(planned) != len(BACKLOG):
            bad.append(f"--dry-run --backfill exited {dry.returncode}, status {status()!r}: {dry.stdout[-200:]}")
        claim = f"record: D344 is already cited at {DIR}/2026-10-01-family-caps-128.md:5; this run gives it to 2026-10-01-family-caps-128.md: "
        if claim not in dry.stdout or "D343 is already" in dry.stdout:
            bad.append(f"the dry run does not name the one hand-claimed D-number: {dry.stdout[-300:]}")
        sized = re.search(rf"{LOG} \d+ -> (\d+) bytes", dry.stdout)
        if not sized:
            bad.append(f"the dry run printed no changelog size: {dry.stdout[-200:]}")
        log, size = (tmp / LOG).read_text(), int(sized.group(1)) if sized else 0
        for pad, archived in ((CAP - size, False), (CAP - size + 1, True)) if sized else ():
            (tmp / LOG).write_text(log + "\n" * pad)
            capped = run("scripts/record_changes.py", "--dry-run", "--backfill")
            after = re.search(rf"{LOG} \d+ -> (\d+) bytes", capped.stdout)
            if capped.returncode or status() != f" M {LOG}\n" or (tmp / LOG).read_text() != log + "\n" * pad:
                bad.append(f"a changelog recorded to {size + pad} bytes exited {capped.returncode}, status {status()!r}")
            if not after or (int(after.group(1)) < size + pad) != archived:
                bad.append(f"a changelog recorded to {size + pad} bytes, the cap {'plus one' if archived else 'itself'}, ended at {after and after.group(1)}")
        (tmp / LOG).write_text(log + "\n" * (CAP - size + 1))
        spare = pathlib.Path(tempfile.mkdtemp(prefix="yi-record-over-"))
        shutil.copytree(tmp, spare, dirs_exist_ok=True)
        real_run = subprocess.run((sys.executable, "-B", "scripts/record_changes.py", "--backfill"), cwd=spare, capture_output=True, text=True)
        made = [p for p in (spare / "docs/archive").glob("changelog-*.md")] if (spare / "docs/archive").is_dir() else []
        if real_run.returncode or len(made) != 1 or "?? docs/archive/" not in git(spare, "status", "--porcelain") or len((spare / LOG).read_bytes()) > LIVE + SLACK:
            bad.append(f"recording a changelog past the cap exited {real_run.returncode}, wrote {len(made)} archive file(s): {real_run.stdout[-200:]}")
        shutil.rmtree(spare, ignore_errors=True)
        (tmp / LOG).write_text(insert_row(log, LOG_HEADER, f"| 0.1.0 | 2026-09-01 | {'x' * CAP} |"))
        stuck = run("scripts/record_changes.py", "--dry-run", "--backfill")
        if stuck.returncode != 1 or f"past blob_size's {CAP}" not in stuck.stdout:
            bad.append(f"a changelog archiving could not fit exited {stuck.returncode}: {stuck.stdout[-200:]!r}")
        (tmp / LOG).write_text(log)
        sh("checkout", "-q", "-b", "topic")
        run("scripts/record_changes.py", "--backfill")
        caught_up = run("scripts/record_changes.py", "--drift")
        if caught_up.returncode or "record: 0 change file(s) unrecorded" not in caught_up.stdout:
            bad.append(f"--drift after the backfill exited {caught_up.returncode}: {caught_up.stdout[-200:]!r}")
        views, dates = verify(tmp, BACKLOG, bad)
        if dates.get("0.532.0") != real["2026-10-01-acp-close-cancels.md"][1]:
            bad.append(f"0.532.0 is dated {dates.get('0.532.0')}, not the day main landed its file")
        source = parse((tmp / DIR / "2026-10-01-wall-on-the-host.md").read_text())[0]["decision"]
        for number, value in zip((345, 346, 347), source):
            cells = tuple(cell.strip() for cell in value.split("|"))
            if adr.row(number, tmp / ARCH) != cells:
                bad.append(f"D{number} reads back as {adr.row(number, tmp / ARCH)}, not {cells}")
            written = tmp / f"docs/solutions/adr/d{number}.md"
            if not written.is_file() or written.read_text() != adr.render(number, *cells):
                bad.append(f"d{number}.md is not its row rendered")
        if "- [D347](adr/d347.md) - " not in views[INDEX]:
            bad.append("the ADR index lacks D347's line")
        sh("add", "-A")
        sh("commit", "-q", "-m", "record")
        if gate().returncode:
            bad.append(f"check_changes refused the recorder's own diff: {gate().stdout.strip()}")
        own = (f"{DIR}/2026-10-24-own.md", None, "---\nissue: Refs #1\n---\nMine.\n", "a new change file beside the recorder's diff")
        judged([own], 0)
        judged([
            (f"{DIR}/2026-10-01-autofix-review-rounds.md", "version: 0.535.0\n", "", "a version bumped with its file unstamped"),
            (ARCH, "version: 0.535.0", "version: 0.536.0", "a version past the recorder's"),
            (f"{DIR}/2026-10-24-own.md", None, "---\nversion: 0.536.0\n---\nMine.\n", "a branch stamping its own file"),
            ("docs/solutions/adr/d900.md", None, "# D900\n", "a hand-written ADR beside the recorder's diff"),
        ], 1)
        if run("scripts/record_changes.py").stdout.strip() != "record: nothing to record" or status():
            bad.append("a second run recorded again")
        sh("checkout", "-q", "main")
        sh("merge", "-q", "--ff-only", "topic")
        land(LATER)
        sh("checkout", "-q", "-b", "later")
        again = run("scripts/record_changes.py")
        if again.returncode:
            bad.append(f"two files landed after the backlog exited {again.returncode}: {again.stdout.strip()}")
        verify(tmp, {**BACKLOG, **LATER}, bad)
        sh("add", "-A")
        sh("commit", "-q", "-m", "record later")
        if gate().returncode:
            bad.append(f"check_changes refused the second record: {gate().stdout.strip()}")
        judged([own], 0)
        judged([(f"{DIR}/2026-10-01-change-files.md", "\n---\n", "\n---\nEdited. ", "an edit to a stamped file main holds")], 1)
        ledger_selfcheck(tmp, sh, run, gate, bad)
    finally:
        shutil.rmtree(tmp)
    if bad:
        print("FAIL record selfcheck\n" + "\n".join(f"  {b}" for b in bad))
        return 1
    print("ok   record selfcheck")
    return 0


if __name__ == "__main__":
    sys.exit(selfcheck() if "--selfcheck" in sys.argv else main(sys.argv[1:]))
