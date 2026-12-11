"""A Yi agent spawns a child whose own bash runs inside a Kali microVM, over a copy of the checkout.

    python kali_child.py [--model provider/model] [--runs 1]

The parent starts one child with isolation="boxlite:kalilinux/kali-rolling", asks it to prove where it
runs and what it can write, and reports the child's answer. The script grades the reported facts and
the host afterwards: no box left, the child's file merged back into the scratch repository.
"""
import argparse
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

import yi_sdk as yi

PROMPT = """Start one child session with rlm.run in the ipython kernel: name="kali-child",
isolation="boxlite:kalilinux/kali-rolling", and this task for it (the child's own bash tool runs
inside a Kali VM over a copy of the repository):

  1. Run `grep ^ID= /etc/os-release` and report the value.
  2. Run `cat seed.txt` and report it, then write the word from-kali into out.txt.
  3. Run `echo x >> .git` and report whether it was refused (the git pointer is read-only there).
  4. Reply with one line: CHILD: {"id": ..., "seed": ..., "git_write_refused": true/false}

Wait for the child with rlm.result, merge its work with rlm.merge_worktree("kali-child"), then
delete it with rlm.delete_subagent. Your final message must end with one line:
RESULT: {"child": <the child's CHILD json>, "merged": true/false}
"""


def scratch_repo() -> Path:
    root = Path(tempfile.mkdtemp(prefix="yi-kali-child-"))
    for args in (["init", "-q", "-b", "main"], ["config", "user.email", "t@example.invalid"],
                 ["config", "user.name", "t"]):
        subprocess.run(["git", *args], cwd=root, check=True)
    (root / "seed.txt").write_text("seed-4417\n")
    subprocess.run(["git", "add", "seed.txt"], cwd=root, check=True)
    subprocess.run(["git", "commit", "-q", "-m", "seed"], cwd=root, check=True)
    return root


def merged_text(repo: Path) -> str:
    try:
        return (repo / "out.txt").read_text().strip()
    except OSError:
        return ""


def boxes_left() -> list:
    out = subprocess.run(["boxlite", "list", "--all", "--format", "json"], capture_output=True, text=True, timeout=60)
    return json.loads(out.stdout or "[]")


def one_run(model) -> list:
    repo = scratch_repo()
    answer = yi.ask(PROMPT, model=model, approve="yolo", cwd=str(repo), here=True, timeout=1500)
    said = answer.text or ""
    match = re.search(r"RESULT:\s*(\{.*\})\s*$", said, re.S)
    if not match:
        return [f"no RESULT line ({answer.final}): {said[-300:]}"]
    got = json.loads(match.group(1))
    child = got.get("child") or {}
    checks = {
        "the child's bash ran in Kali": "kali" in str(child.get("id", "")).lower(),
        "the child read the repository's file": "seed-4417" in str(child.get("seed", "")),
        "the git pointer was read-only": child.get("git_write_refused") is True,
        "the work merged back": got.get("merged") is True and merged_text(repo) == "from-kali",
    }
    problems = [name for name, ok in checks.items() if not ok]
    left = boxes_left()
    if left:
        problems.append(f"boxes left on the host: {[row.get('Names') for row in left]}")
    return problems


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--model", default=None)
    parser.add_argument("--runs", type=int, default=1)
    args = parser.parse_args()
    failed = 0
    for number in range(1, args.runs + 1):
        problems = one_run(args.model)
        print(f"run {number}: {'PASS' if not problems else 'FAIL ' + '; '.join(problems)}")
        failed += bool(problems)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
