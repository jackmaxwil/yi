"""`rlm.map`, `rlm.rounds`, `rlm.places` and the Tree verbs a recipe checks with.

The outputs under vectors/check_outputs were printed by cargo test, clippy, rustc, unittest and
pytest on a throwaway crate and package; only the directory they ran in was renamed to /work.
"""
from __future__ import annotations

import asyncio
import contextlib
import io
import pathlib
import unittest
from unittest import mock

import rlm
from yi.shapes import SCATTER_MAX_ROUNDS as CAP

OUTPUTS = pathlib.Path(__file__).parent / "vectors" / "check_outputs"


class Map(unittest.IsolatedAsyncioTestCase):
    async def test_answers_keep_the_order_of_the_items_whatever_finishes_first(self) -> None:
        async def slow_first(item: int, by: int) -> int:
            await asyncio.sleep(0.03 if item == 0 else 0)
            return item * by

        self.assertEqual(await rlm.map(slow_first, over=range(4), by=10), [0, 10, 20, 30])

    async def test_a_failing_item_is_a_record_in_its_place_and_the_rest_still_answer(self) -> None:
        async def second_fails(item: str) -> str:
            if item == "b":
                raise ValueError("no such thing")
            return item.upper()

        self.assertEqual(await rlm.map(second_fails, over="abc"), ["A", {"failed": "ValueError: no such thing"}, "C"])

    async def host_with_room_for(self, slots: int, items: int) -> tuple[list, int]:
        live, peak = 0, 0

        async def spawn(item: int) -> int:
            nonlocal live, peak
            if live >= slots:
                raise rlm.NoRoom("the host has no room for another session")
            live += 1
            peak = max(peak, live)
            await asyncio.sleep(0.01)
            live -= 1
            return item

        return await asyncio.wait_for(rlm.map(spawn, over=range(items)), timeout=5), peak

    async def test_an_item_the_host_has_no_room_for_waits_for_one_of_its_own(self) -> None:
        for items in (1, 2, 3, 9):
            with self.subTest(items=items):
                answers, peak = await self.host_with_room_for(2, items)
                self.assertEqual(answers, list(range(items)), "one past the room waits, it does not fail")
                self.assertLessEqual(peak, 2)

    async def test_with_no_room_at_all_every_item_is_a_refusal_and_nothing_hangs(self) -> None:
        answers, _ = await self.host_with_room_for(0, 3)
        self.assertEqual(answers, [{"failed": "the host has no room for another session"}] * 3)

    async def test_a_brief_is_asked_of_each_item_as_that_readers_partition(self) -> None:
        asked = []

        async def ask(question: str, partition: list, **kwargs) -> dict:
            asked.append((question, partition, kwargs))
            return {"json": len(partition)}

        with mock.patch.object(rlm, "ask", ask):
            answers = await rlm.map("which line?", over=["local://a.rs#L1-9", ["local://b.rs", "local://c.rs"]], tools=[])
        self.assertEqual(answers, [{"json": 1}, {"json": 2}])
        self.assertEqual(asked[0], ("which line?", ["local://a.rs#L1-9"], {"tools": []}))


class Rounds(unittest.TestCase):
    def test_a_loop_that_breaks_is_not_spent_and_says_nothing(self) -> None:
        said = io.StringIO()
        with contextlib.redirect_stdout(said):
            turn = rlm.rounds()
            for number in turn:
                break
        self.assertEqual((turn.done, turn.spent, said.getvalue()), (1, False, ""))

    def test_a_loop_the_cap_ends_is_spent_and_names_the_cap_where_it_stopped(self) -> None:
        said = io.StringIO()
        with contextlib.redirect_stdout(said):
            turn = rlm.rounds()
            seen = list(turn)
        self.assertEqual((seen, turn.spent), (list(range(1, CAP + 1)), True))
        self.assertIn(f"stopped after {CAP} of {CAP} rounds: rounds cap {CAP}", said.getvalue())


class Places(unittest.TestCase):
    def rows(self, name: str) -> list[tuple]:
        return [(row["path"], row["line"], row["text"]) for row in rlm.places((OUTPUTS / name).read_text())]

    def test_a_failed_cargo_test_gives_each_panic_its_file_and_line(self) -> None:
        self.assertEqual([row[:2] for row in self.rows("cargo_test.txt")], [("tests/doubles.rs", 9), ("tests/doubles.rs", 3)])

    def test_a_compiler_arrow_is_read_with_the_message_above_it(self) -> None:
        self.assertEqual(self.rows("rustc.txt"), [("src/lib.rs", 9, "error[E0308]: mismatched types")])
        self.assertEqual(self.rows("clippy.txt"), [("src/lib.rs", 5, "error: writing `&Vec` instead of `&[_]` involves a new object where a slice will do")])

    def test_python_runners_are_read_in_both_their_forms(self) -> None:
        self.assertEqual(self.rows("pytest.txt"), [("tests/test_doubles.py", 13, "tests/test_doubles.py:13: ValueError"), ("tests/test_doubles.py", 10, "tests/test_doubles.py:10: AssertionError")])
        self.assertEqual(self.rows("unittest.txt"), [("/work/py/tests/test_doubles.py", 13, 'raise ValueError("boom")'), ("/work/py/tests/test_doubles.py", 10, "self.assertEqual(double(2), 4)")])

    def test_a_frame_python_names_in_angle_brackets_is_no_file_and_no_place(self) -> None:
        self.assertEqual(self.rows("python_module.txt"), [("/work/py/test_rotate.py", 2, "from rotate import rotate")])

    def test_output_with_no_place_gives_no_rows_and_a_clock_or_a_version_is_not_a_place(self) -> None:
        self.assertEqual(rlm.places("error: linking failed at 12:30:01 with ld 2.41:7\nexit 1\n"), [])
        self.assertEqual(rlm.places(""), [])


class Trees(unittest.IsolatedAsyncioTestCase):
    def setUp(self) -> None:
        self.sent: list[tuple[str, dict]] = []
        self.answers: dict[str, list[dict]] = {}

        async def fake(kind: str, payload: dict | None = None) -> dict:
            self.sent.append((kind, dict(payload or {})))
            queued = self.answers.get(kind, [{}])
            return dict(queued.pop(0) if len(queued) > 1 else queued[0])

        patch = mock.patch.object(rlm, "host_request", fake)
        patch.start()
        self.addCleanup(patch.stop)

    def kinds(self) -> list[str]:
        return [kind for kind, _ in self.sent]

    async def test_a_fork_used_as_a_block_is_discarded_even_when_the_block_raises(self) -> None:
        self.answers["tree.fork"] = [{"name": "t1", "base": "abc"}]
        with self.assertRaises(ZeroDivisionError):
            async with await rlm.tree().fork() as copy:
                self.assertEqual((copy.name, copy.base), ("t1", "abc"))
                1 / 0
        self.assertEqual(self.sent[-1], ("tree.discard", {"tree": "t1"}))

    async def test_a_red_check_carries_its_places_and_a_red_with_no_place_carries_its_tail(self) -> None:
        self.answers["tree.check"] = [{"state": "red", "output": (OUTPUTS / "rustc.txt").read_text()}, {"state": "red", "output": "x" * 700 + "\nlinker died\n"}, {"state": "green", "output": "src/a.rs:1: fine"}]
        placed = await rlm.tree("f").check("cargo build")
        self.assertEqual(placed.rows, [{"path": "src/lib.rs", "line": 9, "text": "error[E0308]: mismatched types"}])
        bare = await rlm.tree("f").check("cargo build")
        self.assertEqual((len(bare.rows), bare.rows[0]["path"]), (1, None))
        self.assertTrue(bare.rows[0]["text"].endswith("linker died") and len(bare.rows[0]["text"]) <= 600)
        self.assertNotIn("rows", await rlm.tree("f").check("cargo build"))

    async def test_a_check_with_no_command_asks_for_the_gate_by_sending_none(self) -> None:
        self.answers["tree.check"] = [{"state": "green"}]
        await rlm.tree("f").check()
        self.assertEqual(self.sent, [("tree.check", {"tree": "f"})])

    async def both(self, before: str, after: str):
        self.answers.update({"tree.head": [{"tree": "head1"}], "tree.fork": [{"name": "probe", "base": "base0"}],
                             "tree.check": [{"state": before, "why": "no warm directory"}, {"state": after, "output": "tests/a.rs:3: boom"}]})
        return await rlm.tree("fix").both("cargo test a", ["tests/a.rs"])

    async def test_both_proves_only_red_on_the_base_with_the_tests_then_green_on_the_tree(self) -> None:
        proven = await self.both("red", "green")
        self.assertEqual((proven.proven, proven.before, proven.after), (True, "red", "green"))
        self.assertEqual(self.sent[1:6], [
            ("tree.fork", {"from": "fix"}),
            ("tree.rewind", {"tree": "probe", "to": "base0"}),
            ("tree.rewind", {"tree": "probe", "to": "head1", "paths": ["tests/a.rs"]}),
            ("tree.check", {"tree": "probe", "cmd": "cargo test a"}),
            ("tree.discard", {"tree": "probe"}),
        ])
        self.assertEqual(self.sent[6], ("tree.check", {"tree": "fix", "cmd": "cargo test a"}))

    async def test_both_is_not_proven_by_a_test_that_passes_without_the_change_or_fails_with_it(self) -> None:
        self.assertFalse((await self.both("green", "green")).proven)
        self.sent.clear()
        failing = await self.both("red", "red")
        self.assertEqual((failing.proven, failing.rows[0]["path"]), (False, "tests/a.rs"))
        self.sent.clear()
        unjudged = await self.both("abstain", "green")
        self.assertEqual((unjudged.proven, unjudged.why), (False, "before could not be judged: no warm directory"))

    async def test_absent_is_one_check_that_is_green_only_when_git_grep_finds_nothing(self) -> None:
        self.answers["tree.check"] = [{"state": "red", "output": "src/a.rs:4:let old_name = 1;\n"}]
        found = await rlm.tree("f").absent(["old_name", "it's"], skip=["docs/changes"])
        self.assertEqual(found.rows, [{"path": "src/a.rs", "line": 4, "text": "src/a.rs:4:let old_name = 1;"}])
        self.assertEqual(self.sent[0][1]["cmd"], """git grep -nIFw -e old_name -e 'it'"'"'s' -- . ':!docs/changes'; found=$?; [ $found -eq 1 ]""")
        await rlm.tree("f").absent(["Name"], fold=True)
        self.assertEqual(self.sent[1][1]["cmd"], "git grep -nIFwi -e Name -- . ; found=$?; [ $found -eq 1 ]")

    def test_a_tree_given_where_a_name_is_wanted_is_that_tree(self) -> None:
        held = rlm.tree("fix")
        self.assertIs(rlm.tree(held), held)
        self.assertEqual(str(rlm.tree(held)), "fix")


if __name__ == "__main__":
    unittest.main()
