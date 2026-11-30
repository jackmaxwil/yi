"""rlm.ask(remember=True): the kernel's half of a remembered answer. Run with:
PYTHONPATH=python/yi_runtime/src python3 -m unittest discover -q -s python/yi_runtime/tests
"""
from __future__ import annotations

import unittest
from unittest import mock

import rlm

DIGEST = "d" * 64
SCHEMA = {"type": "object", "required": ["colour"]}


class RememberTests(unittest.IsolatedAsyncioTestCase):
    def setUp(self) -> None:
        self.sent: list[tuple[str, dict]] = []
        self.recalled: dict = {"digest": DIGEST}
        self.answer: dict | Exception = {"text": "green", "json": {"colour": "green"}}

        async def fake_host(kind: str, payload: dict | None = None) -> dict:
            self.sent.append((kind, dict(payload or {})))
            if kind == "rlm.recall":
                return self.recalled
            if kind == "rlm.remember":
                return {"stored": True}
            return {"rlm_child_id": "sub-1", "name": "q", "session_dir": "/tmp/q", "model": "m"}

        async def fake_result(handle, *, schema=None, timeout=540.0) -> dict:
            self.sent.append(("result", {"schema": schema}))
            if isinstance(self.answer, Exception):
                raise self.answer
            return self.answer

        async def fake_delete(target) -> None:
            self.sent.append(("delete", {}))

        for patch in (
            mock.patch.object(rlm, "host_request", fake_host),
            mock.patch.object(rlm.RLMSpawnHandle, "result", fake_result),
            mock.patch.object(rlm, "delete_subagent", fake_delete),
        ):
            patch.start()
            self.addCleanup(patch.stop)

    def kinds(self) -> list[str]:
        return [kind for kind, _ in self.sent]

    async def test_a_hit_returns_the_kept_answer_and_spawns_nothing(self) -> None:
        kept = {"text": "green", "json": {"colour": "green"}}
        self.recalled = {"digest": DIGEST, "answer": kept}
        answer = await rlm.ask("colour?", ["local://notes.txt"], schema=SCHEMA, tools=[], remember=True)
        self.assertEqual(answer, kept)
        self.assertEqual(self.kinds(), ["rlm.recall"])
        self.assertEqual(
            self.sent[0][1]["kwargs"],
            {"role": "reader", "partition": ["local://notes.txt"], "tools": [], "schema": SCHEMA},
        )

    async def test_a_miss_spawns_validates_then_stores(self) -> None:
        answer = await rlm.ask("colour?", ["local://notes.txt"], schema=SCHEMA, tools=[], remember=True)
        self.assertEqual(self.kinds(), ["rlm.recall", "rlm.run", "result", "delete", "rlm.remember"])
        self.assertEqual(self.sent[2][1], {"schema": SCHEMA})
        self.assertEqual(self.sent[-1][1], {"digest": DIGEST, "answer": answer})

    async def test_an_answer_that_fails_its_schema_is_never_stored(self) -> None:
        self.answer = RuntimeError('child "q" result rejected: missing required property colour')
        with self.assertRaises(RuntimeError):
            await rlm.ask("colour?", ["local://notes.txt"], schema=SCHEMA, tools=[], remember=True)
        self.assertNotIn("rlm.remember", self.kinds())

    async def test_remember_with_tools_raises_before_any_request(self) -> None:
        for tools in ({}, {"tools": ["read"]}):
            with self.assertRaises(ValueError) as raised:
                await rlm.ask("colour?", ["local://notes.txt"], remember=True, **tools)
            self.assertIn("look past its brief", str(raised.exception))
        self.assertEqual(self.sent, [])

    async def test_without_remember_nothing_is_recalled_or_stored(self) -> None:
        await rlm.ask("colour?", ["local://notes.txt"], tools=[])
        self.assertEqual(self.kinds(), ["rlm.run", "result", "delete"])


if __name__ == "__main__":
    unittest.main()
