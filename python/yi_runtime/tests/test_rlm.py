"""F-B1/F-B4: schema is keyword-only and typed; result() waits on a wall clock.

stdlib unittest only: list_subagents/result are faked at the module boundary for the
handle tests, host_request directly for the module-level guard — no ipykernel, no
event loop of the kernel's own. Run with:
PYTHONPATH=python/yi_runtime/src python3 -m unittest discover -q -s python/yi_runtime/tests
"""
from __future__ import annotations

import asyncio
import contextlib
import io
import inspect
import errno
import json
import pathlib
import pydoc
import tempfile
import shutil
import subprocess
import os
import time
import unittest
from unittest import mock

import rlm

# The host sentences the handle matches on, as the host words them; the Rust side pins the same file.
HOST_TEXTS = json.loads((pathlib.Path(__file__).parent / "vectors" / "host_texts.json").read_text())

# FakeHost replaces rlm.host_request for good; a test of the real reply path restores this one.
REAL_HOST_REQUEST = rlm.host_request


def _runs(pid: int) -> bool:
    """Whether `pid` runs: one that is over and that nobody buried does not."""
    if pathlib.Path("/proc/self").exists():
        with contextlib.suppress(OSError):
            return not pathlib.Path(f"/proc/{pid}/stat").read_text().rsplit(") ", 1)[-1].startswith("Z")
        return False
    look = subprocess.run(["ps", "-o", "stat=", "-p", str(pid)], capture_output=True, text=True)
    return look.stdout.strip()[:1] not in ("", "Z")


def _handle() -> rlm.RLMSpawnHandle:
    return rlm.RLMSpawnHandle(
        rlm_child_id="sub-1", name="n", session_dir=pathlib.Path("/tmp"), model="faux/faux-1"
    )


def _entry(status: str) -> rlm.RLMSubagent:
    return rlm.RLMSubagent(
        rlm_child_id="sub-1",
        active_session_id=None,
        session_id=None,
        session_name="n",
        session_dir=pathlib.Path("/tmp"),
        status=status,
    )


def _wait_reply(state: str, *, name: str = "n", cursor: int = 1) -> dict:
    return {
        "cursor": cursor,
        "changed": [name],
        "updated": [name],
        "states": {name: state},
        "notes": {},
        "timeout_ms": 1000,
        "clamped": False,
    }


class ResultSignatureTests(unittest.IsolatedAsyncioTestCase):
    def test_result_refuses_a_positional_schema(self) -> None:
        h = _handle()
        with self.assertRaises(TypeError):
            h.result(30)
        with self.assertRaises(TypeError):
            rlm.result("n", 30)

    async def test_result_refuses_a_non_dict_schema_before_any_host_round_trip(self) -> None:
        calls: list[int] = []

        async def fake() -> list[rlm.RLMSubagent]:
            calls.append(1)
            return []

        with mock.patch.object(rlm, "list_subagents", fake):
            with self.assertRaises(TypeError):
                await _handle().result(schema=30)
        self.assertEqual(calls, [])

    async def test_result_uses_wait_and_keeps_its_errors(self) -> None:
        """F0a: the handle blocks in rlm.wait with its own cursor, never a listing poll."""
        signature = inspect.signature(rlm.RLMSpawnHandle.result)
        self.assertEqual(signature.parameters["timeout"].default, 540.0)
        self.assertNotIn("poll", signature.parameters)

        async def never_listed() -> list[rlm.RLMSubagent]:
            raise AssertionError("result must not poll list_subagents")

        seen: list[tuple[float, int | None]] = []

        async def wait_to_finished(timeout: float, cursor: int | None = None) -> dict:
            seen.append((timeout, cursor))
            return _wait_reply("running" if len(seen) == 1 else "finished", cursor=len(seen))

        async def fake_result(*args, **kwargs):
            return {"text": "ok"}

        with mock.patch.object(rlm, "list_subagents", never_listed), mock.patch.object(
            rlm, "wait", wait_to_finished
        ), mock.patch.object(rlm, "result", fake_result):
            self.assertEqual(await _handle().result(), {"text": "ok"})
        self.assertEqual([cursor for _, cursor in seen], [0, 1])
        self.assertLessEqual(seen[0][0], 540.0)

        async def wait_without_the_child(timeout: float, cursor: int | None = None) -> dict:
            return _wait_reply("finished", name="other")

        start = time.monotonic()
        with mock.patch.object(rlm, "list_subagents", never_listed), mock.patch.object(
            rlm, "wait", wait_without_the_child
        ):
            with self.assertRaisesRegex(RuntimeError, "no longer registered"):
                await _handle().result(timeout=5)
        self.assertLess(time.monotonic() - start, 1.0)

        waits: list[float] = []

        async def wait_running(timeout: float, cursor: int | None = None) -> dict:
            waits.append(timeout)
            await asyncio.sleep(min(timeout, 0.02))
            return _wait_reply("running")

        with mock.patch.object(rlm, "list_subagents", never_listed), mock.patch.object(
            rlm, "wait", wait_running
        ):
            with self.assertRaises(TimeoutError):
                await _handle().result(timeout=0.05)
        self.assertTrue(waits and all(asked <= 0.05 for asked in waits))
    async def test_a_siblings_digest_does_not_reap_this_child(self) -> None:
        replies = [
            {"cursor": 1, "counts": {"finished": 1, "running": 1}, "causes": {"other": "finished"}, "states": {"other": "finished"}, "notes": {}},
            _wait_reply("finished", cursor=2),
        ]

        async def fake_wait(timeout: float, cursor: int | None = None) -> dict:
            return replies.pop(0)


        async def fake_result(*args, **kwargs):
            return {"text": "ok"}
        async def fake_status(name):
            return {"name": name, "state": "running", "note": None}

        with mock.patch.object(rlm, "wait", fake_wait), mock.patch.object(
            rlm, "status", fake_status
        ), mock.patch.object(rlm, "result", fake_result):
            self.assertEqual(await _handle().result(timeout=1), {"text": "ok"})

    async def test_a_reap_missing_from_the_digest_does_not_wait_out(self) -> None:
        async def fake_wait(timeout: float, cursor: int | None = None) -> dict:
            return {"cursor": 1, "counts": {}, "causes": {}, "states": {}, "notes": {}}

        async def fake_status(name):
            raise rlm.NoSuchChild(name)

        with mock.patch.object(rlm, "wait", fake_wait), mock.patch.object(rlm, "status", fake_status):
            with self.assertRaisesRegex(RuntimeError, "no longer registered"):
                await _handle().result(timeout=0.05)
    async def test_a_finished_child_woken_again_is_waited_on_not_refused(self) -> None:
        """Dies with only needs_you retried: a sibling's request woke the finished child
        between the wait and the read, and the handle raised "still running"."""
        results: list[int] = []

        async def wait_finished(timeout: float, cursor: int | None = None) -> dict:
            return _wait_reply("finished", cursor=len(results) + 1)

        async def woken_then_answer(*args, **kwargs):
            results.append(1)
            if len(results) == 1:
                raise RuntimeError(HOST_TEXTS["still_running"])
            return {"text": "ok"}

        with mock.patch.object(rlm, "wait", wait_finished), mock.patch.object(
            rlm, "result", woken_then_answer
        ):
            self.assertEqual(await _handle().result(timeout=1.0), {"text": "ok"})

    async def test_a_child_waiting_on_your_answer_is_named_not_waited_out(self) -> None:
        """Dies with the ask waited on: the child's request sits in the queue of the turn this
        cell holds, so the handle would stall until the ask timed out on its default."""

        async def wait_asking(timeout: float, cursor: int | None = None) -> dict:
            reply = _wait_reply("needs_you")
            reply["notes"] = {"n": "asks n-3: Which file name?"}
            return reply

        async def still_running(*args, **kwargs):
            raise RuntimeError(HOST_TEXTS["still_running"])

        with mock.patch.object(rlm, "wait", wait_asking), mock.patch.object(
            rlm, "result", still_running
        ):
            with self.assertRaisesRegex(RuntimeError, "asks n-3: Which file name.*reply_to"):
                await _handle().result(timeout=1.0)

    async def test_a_child_asking_its_parent_is_collected_not_timed_out(self) -> None:
        """needs_you with no question pending names a todo the child blocked on you (D165); its
        answer is collectable."""

        async def wait_needs_you(timeout: float, cursor: int | None = None) -> dict:
            return _wait_reply("needs_you")

        async def fake_result(*args, **kwargs):
            return {"text": "which file?"}

        with mock.patch.object(rlm, "wait", wait_needs_you), mock.patch.object(
            rlm, "result", fake_result
        ):
            self.assertEqual(await _handle().result(timeout=1.0), {"text": "which file?"})

        # needs_you also names a running child blocked on the user: the host refuses
        # its result and the handle keeps waiting.
        seen: list[int | None] = []

        async def wait_blocked_then_finished(timeout: float, cursor: int | None = None) -> dict:
            seen.append(cursor)
            state = "needs_you" if len(seen) == 1 else "finished"
            return _wait_reply(state, cursor=len(seen))

        results: list[int] = []

        async def refuse_then_answer(*args, **kwargs):
            results.append(1)
            if len(results) == 1:
                raise RuntimeError(HOST_TEXTS["still_running"])
            return {"text": "ok"}

        with mock.patch.object(rlm, "wait", wait_blocked_then_finished), mock.patch.object(
            rlm, "result", refuse_then_answer
        ):
            self.assertEqual(await _handle().result(timeout=1.0), {"text": "ok"})
        self.assertEqual(seen, [0, 1])
        self.assertEqual(len(results), 2)

    async def test_a_finished_child_forwards_the_schema_as_a_keyword(self) -> None:
        async def fake_wait(timeout: float, cursor: int | None = None) -> dict:
            return _wait_reply("finished")

        calls: list[tuple[tuple, dict]] = []

        async def fake_result(*args, **kwargs):
            calls.append((args, kwargs))
            return {"text": "ok"}

        with mock.patch.object(rlm, "wait", fake_wait), mock.patch.object(
            rlm, "result", fake_result
        ):
            await _handle().result(schema={"type": "object"})
        self.assertEqual(len(calls), 1)
        args, kwargs = calls[0]
        self.assertEqual(args, ("sub-1",))
        self.assertEqual(kwargs, {"schema": {"type": "object"}})

    async def test_ask_spawns_a_reader_reads_its_answer_and_reaps_it(self) -> None:
        sent: list[tuple[str, dict]] = []

        async def fake_host(kind: str, payload: dict) -> dict:
            sent.append((kind, payload))
            return {"rlm_child_id": "sub-1", "name": "q", "session_dir": "/tmp/q", "model": "m"}

        async def fake_result(self, *, schema=None, timeout=540.0) -> dict:
            return {"text": "line 2", "schema": schema}

        reaped: list[str] = []

        async def fake_delete(target) -> None:
            reaped.append(target.rlm_child_id)

        with mock.patch.object(rlm, "host_request", fake_host), mock.patch.object(
            rlm.RLMSpawnHandle, "result", fake_result
        ), mock.patch.object(rlm, "delete_subagent", fake_delete):
            answer = await rlm.ask("which line?", ("local://notes.txt",), schema={"type": "object"})
            await rlm.ask("which line?", "local://notes.txt")
        self.assertEqual(answer, {"text": "line 2", "schema": {"type": "object"}})
        self.assertEqual([kind for kind, _ in sent], ["rlm.run", "rlm.run"])
        self.assertEqual(
            [payload["kwargs"] for _, payload in sent],
            [
                {"role": "reader", "partition": ["local://notes.txt"], "schema": {"type": "object"}},
                {"role": "reader", "partition": ["local://notes.txt"]},
            ],
        )
        self.assertEqual(reaped, ["sub-1", "sub-1"])

    async def test_an_answers_fields_read_directly_and_the_replys_own_keys_win(self) -> None:
        """Incident: four readers answered and ``r.get("findings")`` was None for each, so the
        caller read four failures and asked again."""
        said = {"findings": "line 3 calls it", "text": "the child's own"}
        reply = {"name": "q", "text": json.dumps(said), "json": said}

        async def fake_host(kind: str, payload: dict) -> dict:
            return dict(reply)

        out = io.StringIO()
        with mock.patch.object(rlm, "host_request", fake_host), contextlib.redirect_stdout(out):
            r = await rlm.result("q", schema={"type": "object"})
            await rlm.result("q")
        self.assertEqual((r["findings"], r.get("findings")), ("line 3 calls it", "line 3 calls it"))
        self.assertTrue("json" in r and "findings" not in r, "`in` tests the reply's own keys")
        self.assertEqual((r["json"], r["text"], r.get("missing", 0)), (said, reply["text"], 0))
        self.assertEqual(json.loads(json.dumps(r)), reply)
        with self.assertRaisesRegex(KeyError, "the reply has name, text, json; its json has findings, text"):
            r["finding"]
        self.assertEqual(
            out.getvalue(), "[the answer's own 'text' is r['json']['text']; r['text'] is the reply's]\n"
        )

    async def test_an_answer_with_a_failed_field_is_not_a_failed_item(self) -> None:
        """Dies with ``in`` reading the child's fields: a good answer read as a failed item."""
        said = {"failed": ["test_a"], "value": 1}

        async def fake_host(kind: str, payload: dict) -> dict:
            return {"name": "q", "text": json.dumps(said), "json": said, "value": 1}

        out = io.StringIO()
        with mock.patch.object(rlm, "host_request", fake_host), contextlib.redirect_stdout(out):
            r = await rlm.result("q")
        self.assertEqual(("failed" in r, r["failed"], r.get("failed"), out.getvalue()), (False, ["test_a"], ["test_a"], ""))

    async def test_a_reply_that_is_prose_or_a_bare_list_reads_as_it_did(self) -> None:
        for reply in ({"name": "q", "text": "prose"}, {"name": "q", "text": "[1]", "json": [1]}):
            async def fake_host(kind: str, payload: dict, reply=reply) -> dict:
                return dict(reply)

            with mock.patch.object(rlm, "host_request", fake_host):
                r = await rlm.result("q")
            self.assertEqual((r, r.get("findings"), 0 in r), (reply, None, False))

    async def test_an_ask_that_runs_out_of_time_keeps_its_child_and_names_the_call(self) -> None:
        """Dies with the reap on a timeout: the reader's paid work was deleted as it was about to
        answer. A child that ended badly, and one whose ask was cancelled, are still reaped."""
        reaped: list[str] = []
        ending: BaseException = TimeoutError("child q did not finish within 540.0s")

        async def fake_host(kind: str, payload: dict) -> dict:
            return {"rlm_child_id": "sub-1", "name": "q", "session_dir": "/tmp/q", "model": "m"}

        async def fake_result(self, *, schema=None, timeout=540.0) -> dict:
            raise ending

        async def fake_delete(target) -> None:
            reaped.append(target.rlm_child_id)

        with mock.patch.object(rlm, "host_request", fake_host), mock.patch.object(
            rlm.RLMSpawnHandle, "result", fake_result
        ), mock.patch.object(rlm, "delete_subagent", fake_delete):
            with self.assertRaises(TimeoutError) as late:
                await rlm.ask("which line?", schema={"type": "object"})
            self.assertEqual(
                str(late.exception),
                "child q did not finish within 540.0s; it is still working: "
                "await rlm.result('q', schema={'type': 'object'}, timeout=540) reads its answer, "
                "await rlm.delete_subagent('q') drops it",
            )
            self.assertEqual(await rlm.map("which line?", ["local://a"]), [
                {"failed": "TimeoutError: child q did not finish within 540.0s; it is still working: "
                 "await rlm.result('q', timeout=540) reads its answer, "
                 "await rlm.delete_subagent('q') drops it"}
            ])
            self.assertEqual(reaped, [])
            for ending in (RuntimeError("child failed"), asyncio.CancelledError()):
                with self.assertRaises(type(ending)):
                    await rlm.ask("which line?")
        self.assertEqual(reaped, ["sub-1", "sub-1"])

    async def test_gathered_readers_over_one_partition_say_how_many_share_it(self) -> None:
        sent: list[dict] = []

        async def fake_host(kind: str, payload: dict) -> dict:
            sent.append(payload["kwargs"])
            return {"rlm_child_id": "sub-1", "name": "q", "session_dir": "/tmp/q", "model": "m"}

        with mock.patch.object(rlm, "host_request", fake_host):
            await asyncio.gather(
                rlm.run("first?", partition=["local://a.txt"]),
                rlm.run("second?", partition=["local://a.txt"]),
                rlm.run("other?", partition=["local://b.txt"]),
                rlm.run("shaped?", partition=["local://a.txt"], tools=[]),
            )
            await rlm.run("alone?", partition=["local://a.txt"])
        self.assertEqual([kwargs.get("readers") for kwargs in sent], [2, 2, None, None, None])
        self.assertEqual(rlm._SENDING, {})

    async def test_module_result_refuses_a_non_dict_schema_before_any_host_round_trip(
        self,
    ) -> None:
        calls: list[tuple[tuple, dict]] = []

        async def fake_host_request(*args, **kwargs):
            calls.append((args, kwargs))
            return {}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            with self.assertRaises(TypeError):
                await rlm.result("n", schema=30)
        self.assertEqual(calls, [])


if __name__ == "__main__":
    unittest.main()


class ContextKeysTests(unittest.TestCase):
    def test_an_oversized_value_reaches_the_host_long_enough_to_be_marked(self) -> None:
        # Incident: the kernel cut at exactly the host's cap, so the host's truncation marker never
        # fired and the child read JSON cut mid-list with nothing saying so.
        shell = mock.Mock(user_ns={"xs": list(range(3000))})
        with mock.patch.object(rlm, "get_ipython", lambda: shell):
            resolved = rlm._resolve_context({"context_keys": ["xs"]})
        self.assertGreater(len(resolved["context"]["xs"]), rlm.CONTEXT_VALUE_CAP)
        self.assertEqual(
            resolved["context_chars"],
            {"xs": len(json.dumps(shell.user_ns["xs"]))},
        )


class BlackboardTests(unittest.IsolatedAsyncioTestCase):
    """D164: put/get/ls over RLM_FAMILY_DIR, and a kernel:// object fetch."""

    def setUp(self) -> None:
        self.family = pathlib.Path(tempfile.mkdtemp(prefix="yi-family-"))
        self.env = mock.patch.dict(
            os.environ,
            {"RLM_FAMILY_DIR": str(self.family), "RLM_SESSION_DIR": "/x/rlm-1/sub-abc"},
        )
        self.env.start()

    def tearDown(self) -> None:
        self.env.stop()
        shutil.rmtree(self.family, ignore_errors=True)

    def test_put_get_and_ls_round_trip_with_a_sidecar(self) -> None:
        sidecar = rlm.put("shard_auth", {"findings": [1, 2, 3]})
        self.assertEqual(sidecar["owner"], "sub-abc")
        self.assertEqual(sidecar["type"], "dict")
        self.assertTrue((self.family / "shard_auth.dill").is_file())
        self.assertEqual(rlm.get("shard_auth"), {"findings": [1, 2, 3]})
        self.assertEqual([entry["name"] for entry in rlm.ls()], ["shard_auth"])
        with self.assertRaises(KeyError):
            rlm.get("nothing")
        with self.assertRaises(ValueError):
            rlm.put("../escape", 1)

    def test_a_put_that_fails_midway_leaves_the_previous_sidecar_whole(self) -> None:
        # Incident: the sidecar was written in place, so ENOSPC mid-write left half a JSON file.
        rlm.put("shard", 1)
        before = (self.family / "shard.json").read_text()
        real_os_open, real_fdopen = os.open, os.fdopen
        paths: dict[int, str] = {}

        class Full:
            def __init__(self, handle):
                self.handle = handle

            def __enter__(self):
                return self

            def __exit__(self, *exc):
                self.handle.close()

            def write(self, data):
                self.handle.write(data[: len(data) // 2])
                raise OSError(28, "No space left on device")

        def opening(path, *args, **kwargs):
            fd = real_os_open(path, *args, **kwargs)
            paths[fd] = str(path)
            return fd

        def filling(fd, mode="r", *args, **kwargs):
            handle = real_fdopen(fd, mode, *args, **kwargs)
            return Full(handle) if ".json" in paths.get(fd, "") else handle

        with mock.patch("os.open", opening), mock.patch("os.fdopen", filling):
            with self.assertRaises(OSError):
                rlm.put("shard", 2)
        self.assertEqual(json.loads((self.family / "shard.json").read_text()), json.loads(before))
        self.assertEqual(sorted(path.name for path in self.family.iterdir()), ["shard.dill", "shard.json"])
        self.assertEqual(rlm.get("shard"), 1)

    def test_a_put_never_writes_through_a_link_planted_at_its_tmp_name(self) -> None:
        outside = pathlib.Path(tempfile.mkdtemp(prefix="yi-outside-")) / "victim"
        self.addCleanup(shutil.rmtree, outside.parent, ignore_errors=True)
        outside.write_text("untouched")
        for tmp in ("shard.dill", "shard.json"):
            (self.family / f"{tmp}.tmp-{os.getpid()}").symlink_to(outside)
        rlm.put("shard", 1)
        self.assertEqual(outside.read_text(), "untouched")
        self.assertEqual(rlm.get("shard"), 1)

    async def test_a_kernel_object_fetch_undills_the_path_the_host_names(self) -> None:
        target = self.family / "main.df.dill"
        with open(target, "wb") as handle:
            rlm._serializer().dump([4, 5], handle)
        calls: list[dict] = []

        async def fake_host_request(kind, payload):
            calls.append(payload)
            return {"path": str(target), "bytes": target.stat().st_size}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            self.assertEqual(await rlm.fetch("kernel://main/df"), [4, 5])
        self.assertEqual(calls, [{"url": "kernel://main/df", "object": True}])

        async def text_host_request(kind, payload):
            return {"text": "[4, 5]"}

        with mock.patch.object(rlm, "host_request", text_host_request):
            self.assertEqual(await rlm.fetch("kernel://main/df", as_text=True), "[4, 5]")

    async def test_subscribe_sends_the_address_the_todo_and_seconds_as_milliseconds(self) -> None:
        calls: list[tuple[str, dict]] = []

        async def fake_host_request(kind, payload):
            calls.append((kind, payload))
            return {"job": {"id": "sub-1"}}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            reply = await rlm.subscribe(
                "exec://just check?every=30s",
                create={"label": "make main green", "intent": ["user://3"]},
                filter="ok=false",
                window=90,
                retention={"age": 3600},
            )
            with self.assertRaises(TypeError):
                await rlm.subscribe("exec://true", create={"note": "no label"})
        self.assertEqual(reply, {"job": {"id": "sub-1"}})
        self.assertEqual(calls, [("rlm_heartbeat.create", {
            "address": "exec://just check?every=30s",
            "label": "make main green",
            "prompt": "make main green",
            "intent": ["user://3"],
            "filter": "ok=false",
            "windowMs": 90_000,
            "retention": {"ageMs": 3_600_000},
        })])

    async def test_a_paged_fetch_sends_only_the_keys_it_was_given_and_carries_the_next_offset(self) -> None:
        calls: list[dict] = []

        async def fake_host_request(kind, payload):
            calls.append(payload)
            return {"text": "ab", "next_offset": 2 if "limit" in payload else None}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            whole = await rlm.fetch("local://notes.md")
            page = await rlm.fetch("kernel://sub-1/df", limit=2)
            last = await rlm.fetch("local://notes.md", offset=2)
        self.assertEqual((type(whole), whole), (str, "ab"))
        self.assertEqual((page, page.next_offset, last.next_offset), ("ab", 2, None))
        self.assertEqual(calls[0], {"url": "local://notes.md", "object": False})
        self.assertEqual(calls[1], {"url": "kernel://sub-1/df", "object": False, "limit": 2})
        self.assertEqual(calls[2], {"url": "local://notes.md", "object": False, "offset": 2})


class StatusTests(unittest.IsolatedAsyncioTestCase):
    async def test_status_reads_the_member_list_and_filters_by_name(self) -> None:
        members = [
            {"name": "a", "state": "running", "note": None},
            {"name": "d", "state": "needs_you", "note": "which port?"},
        ]

        async def fake_host_request(kind, payload):
            self.assertEqual(kind, "rlm.status")
            return {"members": members}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            self.assertEqual(await rlm.status(), members)
            self.assertEqual(await rlm.status("d"), members[1])
            self.assertEqual((await rlm.status("d")).state, "needs_you")
            with self.assertRaises(KeyError) as unknown:
                await rlm.status("counter")
        self.assertIn("'a', 'd'", str(unknown.exception))

    async def test_status_names_a_plan_child_by_its_todo_label(self) -> None:
        """Dies with only the full ``<plan>/<todo>`` name matched: the host resolves the label,
        and the entry it returns under the full name was refused as unknown."""

        async def fake_host_request(kind, payload):
            return {"members": [{"name": "audit/ledger", "state": "running"}]}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            self.assertEqual((await rlm.status("ledger")).name, "audit/ledger")

    async def test_a_handle_reads_its_state_from_the_host(self) -> None:
        """Dies with no ``state`` on a spawn handle (the final confirmation's r2 fanout)."""

        async def fake_host_request(kind, payload):
            return {"members": [{"name": "n", "state": "running"}]}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            self.assertEqual(await asyncio.to_thread(lambda: _handle().state), "running")
            with self.assertRaises(AttributeError) as blocked:
                _handle().state
        self.assertIn("(await rlm.status('n')).state", str(blocked.exception))

    async def test_only_a_read_the_model_sees_marks_its_questions_shown(self) -> None:
        """Dies with a helper's read unmarked: the host counted a question quoted to
        ``h.result``'s own wait or ``h.state`` as shown, so a plain send answered it."""
        calls = []

        async def fake_host_request(kind, payload):
            calls.append((kind, payload.get("quiet", False)))
            if kind == "rlm.wait":
                return {"state": "moved", "cursor": 1, "states": {"n": "finished"}}
            if kind == "rlm.result":
                return {"text": "done"}
            return {"members": [{"name": "n", "state": "running"}]}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            await asyncio.to_thread(lambda: _handle().state)
            await _handle().result(timeout=5)
            with self.assertRaises(KeyError):
                await rlm.status("counter")
            await rlm.wait(1)
        self.assertEqual(
            calls,
            [("rlm.status", True), ("rlm.wait", True), ("rlm.result", False),
             ("rlm.status", False), ("rlm.status", True), ("rlm.wait", False)],
        )

    async def test_revoke_sends_the_grace_in_milliseconds(self) -> None:
        sent = []

        async def fake_host_request(kind, payload):
            sent.append((kind, payload))
            return {"revoked": payload["target"]}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            await rlm.revoke("d", grace_s=1.5, reason="out of scope")
        self.assertEqual(sent, [("rlm.revoke", {"target": "d", "grace_ms": 1500, "reason": "out of scope"})])

    async def test_extend_sends_the_extension_in_milliseconds(self) -> None:
        sent = []

        async def fake_host_request(kind, payload):
            sent.append((kind, payload))
            return {"extended": payload["target"], "deadline_ms": 9000, "by_ms": payload["by_ms"]}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            await rlm.extend("d", by_s=1.5)
            with self.assertRaises(ValueError):
                await rlm.extend("d", by_s=0)
        self.assertEqual(sent, [("rlm.extend", {"target": "d", "by_ms": 1500})])

    async def test_service_sends_its_name_brief_and_restart_intensity(self) -> None:
        sent = []

        async def fake_host_request(kind, payload):
            sent.append((kind, payload))
            return {"rlm_child_id": "sub-1", "name": "index", "session_dir": "/tmp/s", "model": "faux/faux-1"}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            handle = await rlm.service("index", "serve the index", restart=1, tokens=500)
            with self.assertRaises(ValueError):
                await rlm.service("index", "serve the index", restart=-1)
        self.assertEqual(handle.name, "index")
        wanted = {"name": "index", "prompt": "serve the index", "restart": 1, "kwargs": {"tokens": 500}}
        self.assertEqual(sent, [("rlm.service", wanted)])


class FindModelsTests(unittest.IsolatedAsyncioTestCase):
    async def test_an_entry_with_cost_and_one_without_both_parse(self) -> None:
        """Dies with ``cost`` dropped from the model, or with an entry lacking it refused."""
        priced = {"provider": "openrouter", "id": "a/b", "name": "B", "selector": "openrouter/a/b",
                  "cost": {"input": 0.8, "output": 1.6}}
        bare = {"provider": "faux", "id": "faux-1", "name": "Faux", "selector": "faux/faux-1"}

        async def fake_host_request(kind, payload):
            return {"models": [priced, bare]}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            models = await rlm.find_models()
        self.assertEqual([model.cost for model in models], [{"input": 0.8, "output": 1.6}, None])
        self.assertEqual([model.selector for model in models], ["openrouter/a/b", "faux/faux-1"])

    async def test_a_search_that_matched_more_prints_the_hosts_cut_row(self) -> None:
        """Dies when the shim drops the host's ``cut`` row, which is the only place the model is
        told how many matches ``limit`` held back and the call that lists them all."""
        row = ("[… 1 of 31 matching models (limit 1); the rest: await rlm.find_models(\"\", limit=31)]")
        priced = {"provider": "openrouter", "id": "a/b", "name": "B", "selector": "openrouter/a/b"}

        async def cut_host_request(kind, payload):
            return {"models": [priced], "cut": row}

        async def whole_host_request(kind, payload):
            return {"models": [priced]}

        with mock.patch.object(rlm, "host_request", cut_host_request):
            whole = io.StringIO()
            with contextlib.redirect_stdout(whole):
                models = await rlm.find_models("", limit=1)
        self.assertEqual(len(models), 1)
        self.assertEqual(whole.getvalue().strip(), row)

        with mock.patch.object(rlm, "host_request", whole_host_request):
            uncut = io.StringIO()
            with contextlib.redirect_stdout(uncut):
                await rlm.find_models()
        self.assertEqual(uncut.getvalue(), "")


class HopLimitTests(unittest.IsolatedAsyncioTestCase):
    async def test_a_letter_past_the_hop_limit_raises_hop_limit_with_the_hosts_words(self) -> None:
        """Dies with the host's hop-limit refusal raised as a bare RuntimeError, which no
        ``except yi.HopLimit`` in a mail loop catches, so the loop retries the letter."""
        import yi

        refusal = ("hop limit: this letter would be hop 21 of a chain, past mail.hopLimit = 20; "
                   "the turn sending it was woken by letter 01a1-7f3e at hop 20, so the chain stops here")

        class HostSaysHopLimit:
            def __init__(self, **_: object) -> None:
                self.reply = None

            def on_msg(self, callback) -> None:
                self.reply = callback

            def open(self, data) -> None:
                self.reply({"content": {"data": {"status": "error", "error": refusal}}})

            def close(self) -> None:
                pass

        with mock.patch.multiple(rlm, Comm=HostSaysHopLimit, host_request=REAL_HOST_REQUEST):
            with self.assertRaises(yi.HopLimit) as stopped:
                await yi.mail.send("history://ops-root", "again?", kind="request")
        self.assertEqual(str(stopped.exception), refusal)


class NoSuchChildTests(unittest.IsolatedAsyncioTestCase):
    async def test_an_unknown_child_raises_one_error_both_excepts_catch(self) -> None:
        """Dies with one miss raised two ways: ``status`` raised KeyError while ``result`` and
        ``delete_subagent`` raised RuntimeError, so no one ``except`` caught all three."""
        refusal = 'No RLM child matches "no-such"; the children are: a'

        class HostSaysNoSuchChild:
            def __init__(self, **_: object) -> None:
                self.reply = None

            def on_msg(self, callback) -> None:
                self.reply = callback

            def open(self, data) -> None:
                self.reply({"content": {"data": {"status": "error", "error": refusal}}})

            def close(self) -> None:
                pass

        async def no_members(kind, payload):
            return {"members": []}

        calls = (lambda: rlm.result("no-such"), lambda: rlm.delete_subagent("no-such"))
        with mock.patch.multiple(rlm, Comm=HostSaysNoSuchChild, host_request=REAL_HOST_REQUEST):
            for call in calls:
                with self.assertRaises(KeyError) as missed:
                    await call()
                self.assertIsInstance(missed.exception, RuntimeError)
                self.assertEqual(str(missed.exception), refusal)
        with mock.patch.object(rlm, "host_request", no_members):
            with self.assertRaises(RuntimeError) as missed:
                await rlm.status("no-such")
        self.assertIs(type(missed.exception), rlm.NoSuchChild)

    async def test_a_negative_or_non_numeric_timeout_is_refused_before_the_host(self) -> None:
        """Dies with ``rlm.receive(-1)`` sent as ``-1000`` ms, which the host replaced by its
        five-minute cap: the wait slept the whole cap and said nothing was clamped."""

        async def fake_host_request(kind, payload):
            self.fail(f"{kind} reached the host with {payload}")

        with mock.patch.object(rlm, "host_request", fake_host_request):
            for bad in (-1, "soon", float("nan")):
                for call in (rlm.wait, rlm.receive, lambda t: rlm.request("a", "hi", t)):
                    with self.assertRaises(ValueError) as refused:
                        await call(bad)
                    self.assertIn(repr(bad), str(refused.exception))


class PlanOpTests(unittest.IsolatedAsyncioTestCase):
    """F0a: plan.op is one host request; rlm.wait carries a cursor."""

    async def test_plan_op_sends_the_payload_shape(self) -> None:
        calls: list[tuple[str, dict]] = []

        async def fake_host_request(kind, payload):
            calls.append((kind, payload))
            return {"ok": True, "revision": 4, "text": "header"}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            reply = await rlm.plan_op("view", {"full": True})
            self.assertEqual(reply, {"ok": True, "revision": 4, "text": "header"})
            kind, payload = calls[-1]
            self.assertEqual(kind, "plan.op")
            self.assertEqual(set(payload), {"request_id", "op", "args"})
            self.assertEqual(payload["op"], "view")
            self.assertEqual(payload["args"], {"full": True})
            self.assertEqual(len(payload["request_id"]), 36)

            await rlm.plan_op("view")
            self.assertEqual(set(calls[-1][1]), {"request_id", "op"})

            await rlm.plan_op(
                "done", {"id": "t1"}, plan="p", request_id="r-1", expected_revision=0
            )
            self.assertEqual(
                calls[-1][1],
                {
                    "request_id": "r-1",
                    "plan": "p",
                    "expected_revision": 0,
                    "op": "done",
                    "args": {"id": "t1"},
                },
            )

    async def test_wait_sends_the_cursor(self) -> None:
        calls: list[tuple[str, dict]] = []

        async def fake_host_request(kind, payload):
            calls.append((kind, payload))
            return _wait_reply("running")

        with mock.patch.object(rlm, "host_request", fake_host_request):
            self.assertEqual(await rlm.wait(1.5), _wait_reply("running"))
            self.assertEqual(calls[-1], ("rlm.wait", {"timeout_ms": 1500}))
            await rlm.wait(2, cursor=7)
            self.assertEqual(calls[-1][1], {"timeout_ms": 2000, "cursor": 7})
            await rlm.wait(2, 9)
            self.assertEqual(calls[-1][1], {"timeout_ms": 2000, "cursor": 9})


KID = {"name": "kid", "state": "running"}


class AwaitLaterTests(unittest.IsolatedAsyncioTestCase):
    """D232's review: code that awaited an rlm coroutine later ran it early, then raised."""

    async def asyncSetUp(self) -> None:
        self.calls: list[str] = []
        handle = {"rlm_child_id": "sub-1", "name": "kid", "session_dir": "/tmp", "model": "faux/faux-1"}
        replies = {"rlm.run": handle, "exec.spawn": {"job_id": 1}, "exec.poll": {"running": False}}
        replies["exec.release"] = {"exit_code": 0, "output": "hi"}

        async def fake_host_request(kind, payload=None):
            self.calls.append(kind)
            await asyncio.sleep(payload["timeout_ms"] / 1000 if kind == "rlm.wait" else 0.05)
            return replies.get(kind, {"members": [KID]})

        patcher = mock.patch.object(rlm, "host_request", fake_host_request)
        patcher.start()
        self.addCleanup(patcher.stop)

    async def test_collected_stored_and_conditional_calls_run_once_where_awaited(self) -> None:
        cs = [rlm.send(name, "hello") for name in ("a", "b")]
        self.assertEqual(self.calls, [])
        await asyncio.gather(*cs)
        gate = asyncio.Semaphore(1)

        async def bounded(coro):
            async with gate:
                return await coro

        handles = await asyncio.gather(*(bounded(rlm.run(prompt)) for prompt in ("x", "y")))
        c = rlm.status()
        stored = await c
        chosen = await (rlm.status("kid") if stored else rlm.status("nobody"))
        chosen = [chosen]
        report = await rlm.bash(
            "printf hi"
        ).wait()
        self.assertEqual([handle.name for handle in handles], ["kid", "kid"])
        self.assertEqual((stored, chosen, report["output"]), ([KID], [KID], "hi"))
        sends = ["agent_message.send"] * 2
        self.assertEqual(self.calls[:6], [*sends, "rlm.run", "rlm.run", "rlm.status", "rlm.status"])

    async def test_mail_sent_unawaited_goes_out_before_an_awaited_result(self) -> None:
        """Dies with un-awaited calls run only after the cell (``mbx-steer`` round 1): the two
        sends landed after the result they were meant to shape."""
        rlm.send("kid", "Include the word BANANA in your final answer.")
        rlm.send("kid", "Include the word CHERRY in your final answer.", followup=True)
        await rlm.status("kid")
        self.assertEqual(self.calls, ["agent_message.send", "agent_message.send", "rlm.status"])

    async def test_a_followup_or_handle_send_goes_out_before_a_later_await(self) -> None:
        """Dies with the wrapper nested: ``rlm.followup`` and ``h.send`` made a second task one
        loop turn late, so a status or request awaited next went out ahead of them."""
        rlm.followup("kid", "Include the word CHERRY.")
        _handle().send("Include the word BANANA.")
        await rlm.status("kid")
        self.assertEqual(self.calls, ["agent_message.send", "agent_message.send", "rlm.status"])

    async def test_only_a_call_nobody_took_is_left_to_report(self) -> None:
        bare, gathered, awaited = (rlm.send("kid", word) for word in ("a", "b", "c"))
        await asyncio.gather(gathered)
        await awaited
        await asyncio.sleep(0.1)
        self.assertEqual([bare.taken, gathered.taken, awaited.taken], [False, True, True])
        self.assertEqual(bare.result(), {"members": [KID]})

    async def test_a_semaphore_throttles_spawns_made_up_front(self) -> None:
        """Dies with every call a task at once: ``calls = [rlm.run(p) ...]`` then ``async with
        sem: await c`` spawned all of them together, and the child cap refused the rest."""
        gate, live, peak = asyncio.Semaphore(1), [0], [0]

        async def counted(kind, payload=None):
            live[0] += 1
            peak[0] = max(peak[0], live[0])
            await asyncio.sleep(0.02)
            live[0] -= 1
            return {"rlm_child_id": "sub-1", "name": "kid", "session_dir": "/tmp", "model": "faux/faux-1"}

        with mock.patch.object(rlm, "host_request", counted):
            calls = [rlm.run(prompt) for prompt in ("x", "y", "z")]
            await asyncio.sleep(0.05)
            for call in calls:
                async with gate:
                    await call
        self.assertEqual(peak, [1])

    async def test_an_interrupt_after_the_cell_cancels_the_calls_left(self) -> None:
        """Dies with ``except Exception`` in ``_settle``: a KeyboardInterrupt skipped the rest,
        and the popped calls ran on unreported."""
        loop = asyncio.new_event_loop()

        async def interrupted():
            raise KeyboardInterrupt

        async def later():
            return 1

        first, rest = interrupted(), later()
        rlm._UNSETTLED[:] = [first, rest]
        with mock.patch.object(asyncio, "get_event_loop", lambda: loop):
            await asyncio.to_thread(self.assertRaises, KeyboardInterrupt, rlm._settle)
        self.assertEqual(inspect.getcoroutinestate(rest), inspect.CORO_CLOSED)
        loop.close()

    async def test_two_tasks_awaiting_stored_calls_do_not_wait_on_each_other(self) -> None:
        loop = asyncio.get_running_loop()

        async def quick() -> float:
            started = loop.time()
            c = rlm.status()
            await c
            return loop.time() - started

        async def slow() -> None:
            w = rlm.wait(1)
            await w

        took, _ = await asyncio.gather(quick(), slow())
        self.assertLess(took, 0.5)


class SurfaceTests(unittest.TestCase):
    """U3: the preloaded object had drifted from the module; now there is one list, ``__all__``."""

    def test_every_public_function_is_in_all_and_help_and_records_its_coroutine(self) -> None:
        # A sibling suite's fake host replaces host_request; only the package's own functions count.
        own = {name: value for name, value in vars(rlm).items() if inspect.isfunction(value) and value.__module__ == "rlm"}
        defined = {name for name in own if not name.startswith("_")}
        self.assertEqual(defined - set(rlm.__all__), set())
        self.assertEqual([name for name in rlm.__all__ if not hasattr(rlm, name)], [])
        bare = [name for name in defined if own[name] is inspect.unwrap(own[name]) and inspect.iscoroutinefunction(own[name])]
        self.assertEqual(bare, [])
        text = pydoc.render_doc(rlm, renderer=pydoc.plaintext)
        self.assertEqual([name for name in sorted(defined) if f"{name}(" not in text], [])

    def test_mcp_public_names_remain_importable(self) -> None:
        from rlm import mcp

        self.assertIs(rlm.McpToolError, mcp.McpToolError)
        self.assertTrue(callable(rlm.McpIntegration))
        self.assertTrue(callable(rlm.NotEnabled))
        self.assertTrue(callable(mcp.reload))
        self.assertTrue(callable(mcp.close))

    def test_a_cancelled_mcp_call_ends_its_client_and_the_server_under_it(self) -> None:
        from rlm import mcp

        with tempfile.TemporaryDirectory() as folder:
            client = pathlib.Path(folder) / "yi"
            # Each ends by itself in 20 s, whatever becomes of this test.
            client.write_text('#!/bin/sh\nsleep 20 &\necho "$$ $!" > "$0.pids"\nwait\n')
            client.chmod(0o755)
            said = pathlib.Path(f"{client}.pids")

            async def cancelled() -> None:
                call = asyncio.create_task(mcp._run(["tools-call"], stdin=b"{}", timeout=20))
                while not (said.exists() and said.read_text().endswith("\n")):
                    await asyncio.sleep(0.01)
                call.cancel()
                with self.assertRaises(asyncio.CancelledError):
                    await call

            with mock.patch.dict(os.environ, {"YI_BIN": str(client)}):
                asyncio.run(cancelled())
            pids = [int(pid) for pid in said.read_text().split()]

        until = time.monotonic() + 5
        while (left := [pid for pid in pids if _runs(pid)]) and time.monotonic() < until:
            time.sleep(0.02)
        self.assertEqual(left, [])



class ReplyTests(unittest.IsolatedAsyncioTestCase):
    """The paid rerun's r1-r3: five guesses at rlm.wait's shape died unpacking or indexing it."""

    async def test_a_wait_reply_reads_by_attribute_and_names_its_keys_when_misread(self) -> None:
        async def fake_host_request(kind, payload=None):
            return _wait_reply("running")

        with mock.patch.object(rlm, "host_request", fake_host_request):
            reply = await rlm.wait(1)
        self.assertEqual((reply.changed, reply["cursor"]), (["n"], 1))
        self.assertEqual(reply, _wait_reply("running"))
        with self.assertRaises(TypeError) as unpacked:
            changed, states = reply
        self.assertIn("cursor, changed", str(unpacked.exception))
        self.assertIn('r["state"]', str(unpacked.exception))
        with self.assertRaises(TypeError):
            reply[0]
        with self.assertRaises(AttributeError):
            reply.nothing
        self.assertEqual(repr(reply), repr(_wait_reply("running")))
        self.assertEqual(json.loads(json.dumps(reply)), _wait_reply("running"))

    async def test_a_helper_pauses_on_a_repeat_the_host_refused(self) -> None:
        """Dies with the refusal of a repeated ``asks`` or ``settled`` wait ending the helper
        that watches one child while another asks."""
        for refusal in (f"{HOST_TEXTS['asking']} parent-1: answer it", HOST_TEXTS["settled"]):
            seen: list[int] = []

            async def fake_host_request(kind, payload=None, refusal=refusal):
                if kind == "rlm.wait":
                    seen.append(payload.get("cursor", -1))
                    if len(seen) == 1:
                        raise RuntimeError(refusal)
                    return _wait_reply("finished")
                if kind == "rlm.result":
                    return {"text": "done"}
                return {}

            with mock.patch.object(rlm, "host_request", fake_host_request):
                self.assertEqual(await _handle().result(timeout=5), {"text": "done"})
            self.assertEqual(len(seen), 2, refusal)


class ControlCommTests(unittest.TestCase):
    def test_a_kernel_without_the_comm_internals_is_refused_by_name(self) -> None:
        shell = mock.Mock(spec=["kernel"], kernel=mock.Mock(spec=[]))
        with mock.patch.object(rlm, "get_ipython", lambda: shell):
            with self.assertRaisesRegex(RuntimeError, "YI_KERNEL_PYTHON"):
                rlm._install_control_comm_handlers()

    def test_a_shell_with_no_kernel_installs_nothing_and_does_not_raise(self) -> None:
        shell = mock.Mock(spec=[])
        with mock.patch.object(rlm, "get_ipython", lambda: shell):
            rlm._install_control_comm_handlers()


class MergeWorktreeTests(unittest.IsolatedAsyncioTestCase):
    async def test_a_check_reaches_the_host_under_the_key_its_handler_reads(self) -> None:
        sent = []

        async def fake_host_request(kind, payload):
            sent.append((kind, payload))
            return {"merged": False}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            await rlm.merge_worktree("child", check="pytest -q")
            await rlm.merge_worktree("child")
        self.assertEqual(
            sent,
            [
                ("rlm.merge_worktree", {"target": "child", "check": "pytest -q"}),
                ("rlm.merge_worktree", {"target": "child"}),
            ],
        )


class OneChildWaitTests(unittest.IsolatedAsyncioTestCase):
    async def test_a_stuck_child_raises_the_same_error_from_either_result_then_returns(self) -> None:
        """Dies with two wait loops: rlm.result(timeout=) kept waiting past a stuck child."""
        for call in (lambda: _handle().result(timeout=5), lambda: rlm.result("n", timeout=5)):
            replies = [_wait_reply("stuck"), _wait_reply("finished", cursor=2)]

            async def fake_wait(timeout: float, cursor: int | None = None) -> dict:
                return replies.pop(0)

            async def fake_host(kind: str, payload: dict) -> dict:
                if replies:
                    raise RuntimeError("child sub-1 is still running")
                return {"text": "ok"}

            async def fake_status(name):
                return {"name": name, "state": "stuck", "note": "five idle minutes"}

            with mock.patch.object(rlm, "wait", fake_wait), mock.patch.object(
                rlm, "host_request", fake_host
            ), mock.patch.object(rlm, "status", fake_status):
                with self.assertRaisesRegex(RuntimeError, "is stuck"):
                    await call()
                self.assertEqual(await call(), {"text": "ok"})

    def test_the_hosts_context_lever_sets_how_much_of_a_value_is_sent(self) -> None:
        shell = mock.Mock(user_ns={"blob": "x" * 9_998})
        with mock.patch.object(rlm, "get_ipython", lambda: shell), mock.patch.dict(
            os.environ, {"RLM_CONTEXT_VALUE_CAP": "16384"}
        ):
            resolved = rlm._resolve_context({"context_keys": ["blob"]})
        self.assertEqual(len(resolved["context"]["blob"]), 10_000)

    def test_a_listing_reads_in_the_roster_words_status_uses(self) -> None:
        roster = {"queued", "running", "finished", "failed", "needs_you", "stuck", "repossession_pending"}
        for host_word in ("running", "completed", "error"):
            entry = {"rlm_child_id": "sub-1", "session_name": "n", "session_dir": "/tmp", "status": host_word}
            self.assertIn(rlm._subagent_from_payload(entry).status, roster)


class SubscriptionTests(unittest.IsolatedAsyncioTestCase):
    async def test_the_paused_notices_remedy_resumes_and_unsubscribe_stops(self) -> None:
        """Dies with no rlm.resume: the paused adapter's notice named a call a cell could not make."""
        sent = []

        async def fake_host_request(kind, payload):
            sent.append((kind, payload))
            return {"jobs": [{"id": "j1", "status": "paused"}]}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            self.assertEqual((await rlm.subscriptions())[0]["id"], "j1")
            await rlm.resume("j1")
            await rlm.unsubscribe("j1")
        self.assertEqual(
            sent[1:],
            [
                ("rlm_heartbeat.update", {"id": "j1", "status": "resume"}),
                ("rlm_heartbeat.delete", {"id": "j1"}),
            ],
        )


class ContainedPutTests(unittest.IsolatedAsyncioTestCase):
    async def test_a_read_only_board_refusal_names_a_remedy_that_works(self) -> None:
        """Dies with the bare EPERM text: a contained child's put named nothing it could do."""
        root = pathlib.Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        # Incident: a 0o555 board refused nothing on the forge runner, whose tests run as root.
        sandboxed = PermissionError(errno.EPERM, "Operation not permitted")
        with mock.patch.dict(os.environ, {"RLM_FAMILY_DIR": str(root / "board")}), \
                mock.patch.object(rlm, "_put", side_effect=sandboxed):
            with self.assertRaises(PermissionError) as refused:
                rlm.put("shard_auth", {"findings": [1, 2]})
        self.assertIn("local://", str(refused.exception))
        path = root / "shard_auth.json"
        path.write_text(json.dumps({"findings": [1, 2]}))

        async def fake_host_request(kind, payload):
            self.assertEqual(payload["url"], f"local://{path}")
            return {"text": path.read_text()}

        with mock.patch.object(rlm, "host_request", fake_host_request):
            page = await rlm.fetch(f"local://{path}", as_text=True)
        self.assertEqual(json.loads(page), {"findings": [1, 2]})
