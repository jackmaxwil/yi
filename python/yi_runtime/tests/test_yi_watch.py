import unittest
from unittest.mock import AsyncMock, patch

import rlm
from yi import watch


class WatchApiTests(unittest.IsolatedAsyncioTestCase):
    async def test_create_list_show_check_cancel_send_expected_host_payloads(self) -> None:
        calls: list[tuple[str, dict]] = []

        async def fake_request(kind: str, payload: dict) -> dict:
            calls.append((kind, payload))
            if kind == "rlm_watch.create":
                return {"watcher": {"id": "watch-1234", "status": "active", "watcher": {"spec": payload}}}
            if kind == "rlm_watch.list":
                return {"watchers": [{"id": "watch-1234", "status": "active"}]}
            if kind == "rlm_watch.show":
                return {"watcher": {"id": payload["id"], "status": "active"}}
            if kind == "rlm_watch.check":
                return {"watcher": {"id": payload["id"], "status": "active"}, "summary": "ok"}
            if kind == "rlm_watch.cancel":
                return {"cancelled": True, "id": payload["id"]}
            raise AssertionError(f"unexpected host verb {kind}")

        with patch.object(rlm, "host_request", new=AsyncMock(side_effect=fake_request)):
            created = await watch.create(
                "ssh buildhost 'test -f /work/run.scored'",
                every="2m",
                fail_probe="ssh buildhost '! kill -0 1234'",
                progress="ssh buildhost 'tail -n 1 /work/progress.log'",
                stall="30m",
                timeout=30,
                todo="train model",
            )
            self.assertEqual(created["id"], "watch-1234")

            listed = await watch.list()
            self.assertEqual(len(listed), 1)
            self.assertEqual(listed[0]["id"], "watch-1234")

            shown = await watch.show("watch-1234")
            self.assertEqual(shown["id"], "watch-1234")

            checked = await watch.check("watch-1234")
            self.assertEqual(checked["summary"], "ok")

            cancelled = await watch.cancel("watch-1234")
            self.assertTrue(cancelled["cancelled"])

        self.assertEqual([kind for kind, _ in calls], [
            "rlm_watch.create",
            "rlm_watch.list",
            "rlm_watch.show",
            "rlm_watch.check",
            "rlm_watch.cancel",
        ])
        create_payload = calls[0][1]
        self.assertEqual(create_payload["every"], "2m")
        self.assertEqual(create_payload["stall"], "30m")
        self.assertEqual(create_payload["timeoutMs"], 30_000)
        self.assertEqual(create_payload["timeoutMs"], 30_000)
        self.assertEqual(create_payload["failProbe"], "ssh buildhost '! kill -0 1234'")
        self.assertEqual(create_payload["progress"], "ssh buildhost 'tail -n 1 /work/progress.log'")
        self.assertEqual(create_payload["todo"], "train model")

    async def test_watch_refuses_empty_probe_before_host_call(self) -> None:
        with self.assertRaises(ValueError):
            await rlm.watch("   ")


if __name__ == "__main__":
    unittest.main()
