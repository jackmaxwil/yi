"""Slice: a set of addresses, never text. The text is read from its source when it is used.

    area = Slice.of(context.value.slices, hits)       # anything with a url, or a path and a line
    area | more        join; ranges that touch are one range
    area - seen        what is in one and not the other
    area <= seen       nothing new
    area.by_file()     one Slice a file
    await area.shards()   pieces that each fit one child's brief, counted in bytes
    list(area)         the addresses, in order: what ``partition=`` takes

Only a file has line ranges (``local://path#L10-40``). Every other address is one item: joined
and subtracted whole, never cut.
"""
from __future__ import annotations

import re
from typing import Any

import rlm

# The host's partition cap, in bytes of numbered lines (`host_texts.json` pins the two together).
BRIEF_CAP = 65_536
# ponytail: the fence the host wraps each entry in, counted high; exact needs a host verb.
ENTRY = 192
RANGED = re.compile(r"^local://(?P<path>[^#]+)#L(?P<first>\d+)(?:-(?P<last>\d+))?(?:@\S+)?$")


def _merged(ranges: Any) -> list[tuple[int, int]]:
    out: list[tuple[int, int]] = []
    for first, last in sorted(ranges):
        if out and first <= out[-1][1] + 1:
            out[-1] = (out[-1][0], max(out[-1][1], last))
        else:
            out.append((first, last))
    return out


class Slice:
    def __init__(self, spans: dict[str, list[tuple[int, int]]] | None = None, items: Any = ()) -> None:
        self._spans = {path: _merged(ranges) for path, ranges in sorted((spans or {}).items()) if ranges}
        self._items = tuple(dict.fromkeys(items))

    @classmethod
    def of(cls, *things: Any) -> "Slice":
        """A Slice from addresses, rows with a ``url`` (and a ``line``), rows with a ``path`` and a
        ``line``, other Slices, or lists of any of them. A row that names no place is skipped."""
        spans: dict[str, list[tuple[int, int]]] = {}
        items: list[str] = []

        def take(thing: Any) -> None:
            if isinstance(thing, Slice):
                for path, ranges in thing._spans.items():
                    spans.setdefault(path, []).extend(ranges)
                items.extend(thing._items)
            elif isinstance(thing, str):
                found = RANGED.match(thing)
                if found:
                    first = int(found["first"])
                    spans.setdefault(found["path"], []).append((first, int(found["last"] or first)))
                else:
                    items.append(thing)
            elif isinstance(thing, dict):
                url, line = thing.get("url"), thing.get("line")
                if url and line and not RANGED.match(url) and url.startswith("local://"):
                    spans.setdefault(url.removeprefix("local://").split("#")[0], []).append((int(line), int(line)))
                elif url and line and RANGED.match(url):
                    spans.setdefault(RANGED.match(url)["path"], []).append((int(line), int(line)))
                elif url:
                    take(url)
                elif thing.get("path") and line:
                    spans.setdefault(thing["path"], []).append((int(line), int(line)))
            elif thing is not None:
                for each in thing:
                    take(each)

        take(things)
        return cls(spans, items)

    def __iter__(self) -> Any:
        for path, ranges in self._spans.items():
            for first, last in ranges:
                yield f"local://{path}#L{first}-{last}"
        yield from self._items

    def __len__(self) -> int:
        return sum(len(ranges) for ranges in self._spans.values()) + len(self._items)

    def __eq__(self, other: Any) -> bool:
        return isinstance(other, Slice) and (self._spans, set(self._items)) == (other._spans, set(other._items))

    def __repr__(self) -> str:
        lines = sum(last - first + 1 for ranges in self._spans.values() for first, last in ranges)
        return f"Slice({len(self)} addresses in {len(self._spans)} files, {lines} lines)"

    def __or__(self, other: "Slice") -> "Slice":
        return Slice.of(self, other)

    def __sub__(self, other: "Slice") -> "Slice":
        left: dict[str, list[tuple[int, int]]] = {}
        for path, ranges in self._spans.items():
            for first, last in ranges:
                for cut_first, cut_last in other._spans.get(path, ()):
                    if cut_last < first or cut_first > last:
                        continue
                    if cut_first > first:
                        left.setdefault(path, []).append((first, cut_first - 1))
                    first = cut_last + 1
                if first <= last:
                    left.setdefault(path, []).append((first, last))
        return Slice(left, [item for item in self._items if item not in other._items])

    def __le__(self, other: "Slice") -> bool:
        return len(self - other) == 0

    def by_file(self) -> list["Slice"]:
        """One Slice a file, then one an item."""
        return [Slice({path: ranges}) for path, ranges in self._spans.items()] + [Slice(items=[item]) for item in self._items]

    async def shards(self) -> list["Slice"]:
        """This Slice cut into pieces that each fit one child's brief, in order. A range too big
        for a brief is halved until it fits; one line too big for a brief is a shard alone, which
        the host cuts and says so."""
        pieces: list[tuple[str, int]] = []

        async def size(address: str, first: int = 1) -> int | None:
            page = await rlm.fetch(address, as_text=True)
            if getattr(page, "next_offset", None) is not None:
                return None
            return ENTRY + len(address) + sum(len(str(first + at)) + 2 + len(line.encode("utf-8")) for at, line in enumerate(str(page).splitlines()))

        async def place(path: str, first: int, last: int) -> None:
            address = f"local://{path}#L{first}-{last}"
            cost = await size(address, first)
            if (cost is None or cost > BRIEF_CAP) and first < last:
                middle = (first + last) // 2
                await place(path, first, middle)
                await place(path, middle + 1, last)
            else:
                pieces.append((address, cost if cost is not None else BRIEF_CAP))

        for path, ranges in self._spans.items():
            for first, last in ranges:
                await place(path, first, last)
        for item in self._items:
            cost = await size(item)
            if (cost is None or cost > BRIEF_CAP) and item.startswith("local://") and "#" not in item:
                lines = len(str(await rlm.fetch(item, as_text=True)).splitlines())
                await place(item.removeprefix("local://"), 1, max(lines, 1))
            else:
                pieces.append((item, cost if cost is not None else BRIEF_CAP))
        shards: list[list[str]] = []
        room = 0
        for address, cost in pieces:
            if not shards or cost > room:
                shards.append([])
                room = BRIEF_CAP
            shards[-1].append(address)
            room -= min(cost, room)
        return [Slice.of(shard) for shard in shards]

    async def atomic(self) -> bool:
        """True when the whole Slice fits one child's brief."""
        return len(await self.shards()) <= 1
