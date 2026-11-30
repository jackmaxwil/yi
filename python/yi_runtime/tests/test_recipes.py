"""`yi.recipes.bisect` and `refute` over a faked host, and their two git helpers over real git.

Run with: PYTHONPATH=python/yi_runtime/src python3 -m unittest discover -q -s python/yi_runtime/tests
"""
from __future__ import annotations

import math
import pathlib
import shlex
import subprocess
import tempfile
import unittest
from unittest import mock

import rlm
from yi.recipes import bisect, refute
from yi.recipes.tasks import FENCE, hunks, undo


class Host:
    """Trees, checks and git as the host answers them: `commits` after the good one, bad from `bad_from`."""

    def __init__(self, commits: int = 0, bad_from: int = 1) -> None:
        self.commits, self.bad_from = commits, bad_from
        self.ancestor, self.abstain_at = True, None
        self.forks: dict[str, dict] = {}
        self.discarded: list[str] = []
        self.jobs: dict[int, dict] = {}
        self.checks = 0
        self.files: dict[str, dict] = {}
        self.noticed: set[str] = set()
        self.unappliable: set[str] = set()
        self.whole = "green"

    def git(self, args: list[str], tree: str | None) -> tuple[int, str]:
        if args[:2] == ["merge-base", "--is-ancestor"]:
            return (0, "") if self.ancestor else (1, "")
        if args[0] == "rev-list":
            return 0, str(self.commits)
        if args[0] == "rev-parse":
            back = int(args[1].split("~")[1].split("^")[0])
            return 0, f"commit-{self.commits - back}"
        if args[0] == "show":
            return 0, f"subject of {args[-1]}\n a.rs | 2 +-\n 1 file changed"
        if args[:3] == ["diff", "HEAD", "--name-only"]:
            return 0, "\n".join(self.files) + "\n"
        raise AssertionError(f"unexpected git {args}")

    async def request(self, kind: str, payload: dict | None = None) -> dict:
        payload = payload or {}
        if kind == "exec.spawn":
            command, tree = payload["command"], payload.get("tree")
            if command.startswith("git apply -R"):
                body = command.split("\n", 1)[1]
                undone = next((name for name in sorted(self.noticed | self.unappliable) if name in body), "other")
                self.forks[tree]["undone"] = undone
                code, output = (1, "error: patch failed") if undone in self.unappliable else (0, "")
            else:
                code, output = self.git(shlex.split(command)[1:], tree)
            self.jobs[len(self.jobs)] = {"exit_code": code, "output": output, "killed": False}
            return {"job_id": len(self.jobs) - 1}
        if kind == "exec.poll":
            return {"running": False}
        if kind == "exec.release":
            return self.jobs[payload["job_id"]]
        if kind == "tree.fork":
            name = f"t{len(self.forks)}"
            self.forks[name] = {"at": payload.get("at"), "from": payload["from"]}
            return {"name": name}
        if kind == "tree.discard":
            self.discarded.append(payload["tree"])
            return {}
        if kind == "tree.diff":
            return self.files[payload["path"]]
        if kind == "tree.check":
            self.checks += 1
            fork = self.forks.get(payload["tree"], {})
            if fork.get("at"):
                index = int(fork["at"].split("-")[1])
                if index == self.abstain_at:
                    return {"state": "abstain", "why": "no warm directory came free"}
                return {"state": "red" if index >= self.bad_from else "green"}
            if "undone" in fork:
                return {"state": "red" if fork["undone"] in self.noticed else "green"}
            return {"state": self.whole, "output": "boom"}
        raise AssertionError(f"unexpected {kind}")


class Recipes(unittest.IsolatedAsyncioTestCase):
    def host(self, *args, **kwargs) -> Host:
        host = Host(*args, **kwargs)
        patch = mock.patch.object(rlm, "host_request", host.request)
        patch.start()
        self.addCleanup(patch.stop)
        return host

    async def test_bisect_finds_the_first_bad_commit_in_about_log_two_checks(self) -> None:
        for commits in (1, 2, 3, 7, 8, 33):
            for bad_from in range(1, commits + 1):
                with self.subTest(commits=commits, bad_from=bad_from):
                    host = self.host(commits, bad_from)
                    found = await bisect("make test", good="abc")
                    self.assertEqual(found.commit, f"commit-{bad_from}")
                    self.assertEqual(found.subject, f"subject of commit-{bad_from}")
                    self.assertEqual(found.changed, ["a.rs | 2 +-"])
                    self.assertLessEqual(host.checks, math.ceil(math.log2(commits)) + 2)
                    self.assertEqual(sorted(host.discarded), sorted(host.forks), "every probe's fork is discarded")

    async def test_bisect_says_so_when_the_head_commit_passes_or_the_good_one_fails(self) -> None:
        host = self.host(4, bad_from=5)
        clean = await bisect("make test", good="abc")
        self.assertEqual((clean.commit, host.checks), (None, 1))
        self.assertIn("uncommitted", clean.why)
        self.host(4, bad_from=0)
        wrong = await bisect("make test", good="abc")
        self.assertIsNone(wrong.commit)
        self.assertIn("not a good commit", wrong.why)

    async def test_bisect_stops_on_a_check_nobody_could_judge_and_names_why(self) -> None:
        host = self.host(8, bad_from=7)
        host.abstain_at = 4
        found = await bisect("make test", good="abc")
        self.assertIsNone(found.commit)
        self.assertIn("no warm directory came free", found.why)
        self.assertEqual(sorted(host.discarded), sorted(host.forks))

    async def test_bisect_refuses_a_good_commit_that_is_not_an_ancestor(self) -> None:
        self.host(4).ancestor = False
        with self.assertRaisesRegex(RuntimeError, "merge-base --is-ancestor"):
            await bisect("make test", good="abc")

    def change(self, host: Host) -> None:
        patch = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1,1 +1,1 @@\n-old\n+covered\n@@ -9,1 +9,1 @@\n-old\n+bare\n"
        host.files = {
            "src/a.rs": {"patch": patch},
            "tests/a.rs": {"patch": patch},
            "docs/a.md": {"patch": patch},
            "src/b.rs": {"patch": "diff --git a/src/b.rs b/src/b.rs\n--- a/src/b.rs\n+++ b/src/b.rs\n@@ -3,0 +4,2 @@\n+#[test]\n+fn it_holds() {}\n"},
        }
        host.noticed = {"covered"}

    async def test_refute_returns_the_hunk_no_test_noticed_and_skips_tests_and_docs(self) -> None:
        host = self.host()
        self.change(host)
        found = await refute(rlm.tree("fix"), "make test")
        self.assertEqual([(row["path"], row["line"]) for row in found.unnoticed], [("src/a.rs", 9)])
        self.assertIn("+bare", found.unnoticed[0]["hunk"])
        self.assertEqual((found.tried, found.untried), (2, []))
        self.assertEqual(sorted(host.discarded), sorted(host.forks))

    async def test_refute_tries_nothing_when_the_check_is_red_on_the_change_itself(self) -> None:
        host = self.host()
        self.change(host)
        host.whole = "red"
        found = await refute(rlm.tree("fix"), "make test")
        self.assertEqual((found.tried, found.unnoticed), (0, []))
        self.assertIn("proves nothing", found.summary)

    async def test_refute_names_what_it_could_not_try(self) -> None:
        host = self.host()
        self.change(host)
        host.files["src/a.rs"]["cut"] = "[… kept 16384 of 20000 bytes of src/a.rs: patch cap]"
        host.files["src/c.rs"] = {"patch": "--- a/src/c.rs\n+++ b/src/c.rs\n@@ -1,1 +1,1 @@\n-old\n+stuck\n"}
        host.files["src/d.rs"] = {"patch": f"--- a/src/d.rs\n+++ b/src/d.rs\n@@ -1,1 +1,1 @@\n-old\n+{FENCE}\n"}
        host.unappliable = {"stuck"}
        found = await refute(rlm.tree("fix"), "make test")
        self.assertEqual(found.tried, 1, "the cut file's last hunk is not tried")
        whys = {row["path"]: row["why"] for row in found.untried}
        self.assertIn("patch cap", whys["src/a.rs"])
        self.assertIn("did not come out", whys["src/c.rs"])
        self.assertIn(FENCE, whys["src/d.rs"])
        self.assertIn("3 not tried", found.summary)

    async def test_refute_keeps_to_the_paths_it_is_given(self) -> None:
        host = self.host()
        self.change(host)
        host.files["lib/z.rs"] = dict(host.files["src/a.rs"])
        found = await refute(rlm.tree("fix"), "make test", paths=["lib/"])
        self.assertEqual({row["path"] for row in found.unnoticed}, {"lib/z.rs"})


class RealGit(unittest.TestCase):
    """The patch is git's own, and the command is run by a shell: a parse of a hand-made patch proves nothing."""

    def test_undo_takes_one_hunk_of_a_real_patch_back_out_and_leaves_the_other(self) -> None:
        with tempfile.TemporaryDirectory() as root:
            repo = pathlib.Path(root)

            def git(*args: str) -> str:
                done = subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", *args], cwd=repo, capture_output=True, text=True, check=True)
                return done.stdout

            git("init", "-q")
            first = [f"line {n}" for n in range(40)]
            (repo / "a.txt").write_text("\n".join(first) + "\n")
            git("add", "a.txt")
            git("commit", "-q", "-m", "first")
            second = list(first)
            second[2], second[30] = "ünïcode two", "thirty"
            (repo / "a.txt").write_text("\n".join(second) + "\n")
            header, found = hunks(git("diff", "HEAD", "--", "a.txt"))
            self.assertEqual(len(found), 2)
            self.assertTrue(header.startswith("diff --git"))
            subprocess.run(["sh", "-c", undo(header, found[1])], cwd=repo, check=True, capture_output=True)
            now = (repo / "a.txt").read_text().splitlines()
            self.assertEqual((now[2], now[30]), ("ünïcode two", "line 30"))

    def test_a_patch_with_no_hunk_has_none_and_a_marked_hunk_is_not_run(self) -> None:
        self.assertEqual(hunks("Binary files a/x and b/x differ\n"), ("Binary files a/x and b/x differ\n", []))
        self.assertIsNone(undo("--- a\n+++ b\n", f"@@ -1 +1 @@\n+{FENCE}\n"))


if __name__ == "__main__":
    unittest.main()
