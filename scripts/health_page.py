#!/usr/bin/env python3
"""Yi's own failures on this machine, as one comment on a forge issue, edited in place.

    health_page.py                 print the page
    health_page.py <issue>         post it, or edit the one posted before
    health_page.py --selfcheck

Run by hand. Ids and counts only: an error's words can hold a path or a person's code, so the page
never carries them, and `yi debug report <id> with-text` is where a person reads one first."""
import json, pathlib, subprocess, sys, time

import forgejo_pr_comment

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "python/yi_sdk/src/yi_sdk/kit"))
import forge  # noqa: E402

REPO, TOP = "apex/yi", 20
MARKER = "Yi health, by `scripts/health_page.py`"


def table(title, group, top=TOP):
    day = lambda ms: time.strftime("%Y-%m-%d", time.gmtime(ms / 1000))
    rows = group["rows"]
    out = [f"## {title}: {group['sessions']} sessions, {group['calls']} calls", "",
           "| id | whose | tool | lost | total | sessions | first | last | next |", "|---|---|---|---|---|---|---|---|---|"]
    out += [f"| `{r['id']}` | {r['whose']} | {r['tool']} | {r['lost']} | {r['total']} | {r['sessions']} | {day(r['firstMs'])} | {day(r['lastMs'])} | {r['next']} |"
            for r in rows[:top]]
    if len(rows) > top:
        out.append(f"\n[… {top} of {len(rows)} failures (TOP {top}); the rest: yi stats --by failures --json]")
    return "\n".join(out)


def page(report):
    body = [MARKER, "", f"Last {report['since']}, yi {report['version']}.", "", table("People's sessions", report["own"]), "",
            table("Automated runs", report["automated"])]
    if report["rising"]:
        body += ["", "Rising, on trial: " + ", ".join(f"`{i}`" for i in report["rising"])]
    return "\n".join(body) + "\n"


def selfcheck():
    row = {"id": "held/a4b7ba5fb562", "whose": "Yi", "tool": "answer", "line": "words of /Users/ann", "lost": 3, "total": 4,
           "sessions": 2, "firstMs": 0, "lastMs": 86400000, "next": "yi debug report held/a4b7ba5fb562"}
    group = lambda n: {"sessions": 2, "calls": 9, "rows": [row] * n}
    said = page({"since": "30d", "version": "0.1.0", "own": group(TOP), "automated": group(TOP + 1), "rising": [row["id"]]})
    assert "ann" not in said, "an error's words reached the page"
    assert said.startswith(MARKER + "\n"), "the first line is what finds the comment again"
    assert said.count("| 1970-01-01 | 1970-01-02 |") == 2 * TOP and said.count("[…") == 1 and f"{TOP} of {TOP + 1}" in said, said
    print("ok   health page selfcheck")


def main():
    if sys.argv[1:] == ["--selfcheck"]:
        return selfcheck()
    body = page(json.loads(subprocess.run(["yi", "stats", "--by", "failures", "--json"], capture_output=True, text=True, check=True, timeout=120).stdout))
    if not sys.argv[1:]:
        return print(body)

    def call(method, path, payload):
        answer = forge.api(method, path, payload, timeout=30)
        if answer is None or (isinstance(answer, dict) and "id" not in answer):
            sys.exit(f"the forge refused {method} {path}: {(answer or {}).get('message', 'not found')}")
        return answer
    forgejo_pr_comment.upsert(call, "", REPO, int(sys.argv[1]), body)
    print(f"posted on {REPO}#{int(sys.argv[1])}")


if __name__ == "__main__":
    main()
