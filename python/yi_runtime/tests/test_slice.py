"""`yi.slice.Slice`: the five operations, and shards against the host's own cap arithmetic."""
from __future__ import annotations

import json
import pathlib
import unittest
from unittest import mock

import rlm
from yi.slice import BRIEF_CAP, ENTRY, Slice

TEXTS = json.loads((pathlib.Path(__file__).parent / "vectors" / "host_texts.json").read_text())


class Algebra(unittest.TestCase):
    def test_of_takes_addresses_ranked_rows_quotes_and_check_rows_and_skips_a_row_with_no_place(self) -> None:
        made = Slice.of("local://a.rs#L10-20", [{"url": "local://a.rs#L21-30", "symbol": "f", "role": "task"}], {"url": "local://b.rs#L1-90", "line": 7, "text": "x"},
                        {"url": "local://c.rs", "line": 4}, {"path": "d.rs", "line": 9, "text": "boom"}, {"path": None, "line": None, "text": "linker died"}, "history://self/tail/3", "local://a.rs#L5@abc123")
        self.assertEqual(list(made), ["local://a.rs#L5-5", "local://a.rs#L10-30", "local://b.rs#L7-7", "local://c.rs#L4-4", "local://d.rs#L9-9", "history://self/tail/3"])

    def test_join_merges_ranges_that_overlap_or_touch_and_keeps_an_item_once(self) -> None:
        joined = Slice.of("local://a.rs#L1-10", "plan://p/1") | Slice.of("local://a.rs#L11-12", "local://a.rs#L3-4", "local://a.rs#L40-41", "plan://p/1")
        self.assertEqual(list(joined), ["local://a.rs#L1-12", "local://a.rs#L40-41", "plan://p/1"])
        self.assertEqual(len(joined), 3)

    def test_subtract_cuts_the_middle_out_of_a_range_and_takes_an_item_whole(self) -> None:
        left = Slice.of("local://a.rs#L1-100", "local://b.rs#L1-5", "plan://p/1", "plan://p/2") - Slice.of("local://a.rs#L40-60", "local://a.rs#L100", "local://b.rs#L1-9", "plan://p/2")
        self.assertEqual(list(left), ["local://a.rs#L1-39", "local://a.rs#L61-99", "plan://p/1"])
        self.assertEqual(list(Slice.of("local://a.rs#L5-5") - Slice.of("local://a.rs#L5-5")), [])

    def test_nothing_new_is_what_le_says_and_an_empty_slice_is_false(self) -> None:
        seen = Slice.of("local://a.rs#L1-50", "plan://p/1")
        self.assertTrue(Slice.of("local://a.rs#L10-20", "plan://p/1") <= seen)
        self.assertFalse(Slice.of("local://a.rs#L10-51") <= seen)
        self.assertFalse(Slice.of("plan://p/2") <= seen)
        self.assertFalse(Slice())
        self.assertTrue(Slice() <= seen)

    def test_by_file_is_one_slice_a_file_then_one_an_item(self) -> None:
        parts = Slice.of("local://b.rs#L1-2", "local://a.rs#L1-2", "local://a.rs#L9-9", "plan://p/1").by_file()
        self.assertEqual([list(part) for part in parts], [["local://a.rs#L1-2", "local://a.rs#L9-9"], ["local://b.rs#L1-2"], ["plan://p/1"]])


class Shards(unittest.IsolatedAsyncioTestCase):
    def files(self, files: dict[str, list[str]]) -> None:
        async def fetch(url: str, **_) -> str:
            path, _, span = url.removeprefix("local://").partition("#L")
            lines = files[path]
            if span:
                first, _, last = span.partition("-")
                lines = lines[int(first) - 1:int(last or first)]
            return "".join(line + "\n" for line in lines)

        patch = mock.patch.object(rlm, "fetch", fetch)
        patch.start()
        self.addCleanup(patch.stop)

    def cap_filling(self, extra: int) -> list[str]:
        """The file `reader_e2e::a_partition_at_its_cap_is_whole_and_one_byte_over_is_cut_loudly`
        writes: 64 numbered lines that fill the cap to the byte, the last one `extra` longer."""
        return ["x" * (1023 - len(f"{number}:") + (extra if number == 64 else 0)) for number in range(1, 65)]

    def test_the_cap_is_the_one_the_host_names_when_it_cuts(self) -> None:
        self.assertEqual(TEXTS["partition_cap"], f"partition cap {BRIEF_CAP} bytes")

    async def test_a_file_the_host_cuts_by_one_line_is_two_shards_and_never_one(self) -> None:
        self.files({"big.txt": self.cap_filling(1), "small.txt": ["x"] * 3})
        whole = Slice.of("local://big.txt#L1-64")
        shards = await whole.shards()
        self.assertEqual(len(shards), 2)
        self.assertEqual(Slice.of(*shards), whole, "nothing is lost and nothing is added")
        self.assertFalse(await whole.atomic())
        self.assertTrue(await Slice.of("local://small.txt#L1-3").atomic())

    async def test_shards_are_counted_in_bytes_as_the_host_counts_a_numbered_line(self) -> None:
        line = "é" * 500
        fits = (BRIEF_CAP - ENTRY - len("local://wide.txt#L1-00")) // (len(line.encode()) + 4)
        self.files({"wide.txt": [line] * (fits + 1)})
        self.assertEqual(len(await Slice.of(f"local://wide.txt#L1-{fits}").shards()), 1)
        self.assertEqual(len(await Slice.of(f"local://wide.txt#L1-{fits + 1}").shards()), 2, "one line past the cap, counted in bytes not characters")

    async def test_small_spans_pack_in_order_and_a_whole_file_too_big_is_cut_by_lines(self) -> None:
        self.files({"a.rs": ["x" * 100] * 900, "b.rs": ["y"] * 10})
        packed = await Slice.of("local://b.rs#L1-5", "local://b.rs#L8-9", "local://a.rs#L1-10").shards()
        self.assertEqual([list(shard) for shard in packed], [["local://a.rs#L1-10", "local://b.rs#L1-5", "local://b.rs#L8-9"]])
        cut = await Slice.of("local://a.rs").shards()
        self.assertEqual(len(cut), 2)
        self.assertEqual(Slice.of(*cut), Slice.of("local://a.rs#L1-900"))

    async def test_one_line_bigger_than_a_brief_is_a_shard_alone(self) -> None:
        self.files({"one.txt": ["z" * (BRIEF_CAP + 10), "tail"]})
        self.assertEqual([list(shard) for shard in await Slice.of("local://one.txt#L1-2").shards()], [["local://one.txt#L1-1"], ["local://one.txt#L2-2"]])


if __name__ == "__main__":
    unittest.main()
