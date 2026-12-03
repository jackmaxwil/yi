"""`yi_sdk.aio` in a cell of Yi's kernel, with no binary: a stand-in `rlm` answers each verb with the
reply the binary recorded for it over `_yi/host` (crates/types/tests/fixtures/acp/host), passed through
what the kernel's bridge and `rlm.host_request` do to a reply on the way."""
import asyncio, os, pathlib, sys, types, unittest
from unittest import mock

import yi_sdk
import yi_sdk.aio as yi
from yi_sdk import _core
from test_host import answered, recorded, HOST

LATEST = HOST.with_name("host-v8.jsonl")
# Set by Yi on every kernel it starts (crates/runtime/src/kernel.rs `kernel_env`).
KERNEL_ENV = {"RLM_CONTEXT_VALUE_CAP": "4000"}


def kernel(host_request, live=True):
    """A stand-in for the kernel's `rlm` module: its comm class, its shell, its host channel."""
    shell = types.SimpleNamespace(kernel=object() if live else None)
    return types.SimpleNamespace(Comm=object, get_ipython=lambda: shell, host_request=host_request)


def bridged(result):
    """A reply as a cell receives it: crates/kernel/src/pump.rs writes `status: ok` over the
    handler's own, and `rlm.host_request` drops `status` before returning."""
    envelope = {"status": "ok", **result, "status": "ok"}
    return {k: v for k, v in envelope.items() if k != "status"}


class Inside(unittest.TestCase):
    def setUp(self):
        self.asked, self.replies = [], {}
        self.addCleanup(sys.modules.pop, "rlm", None)
        env = mock.patch.dict(os.environ, KERNEL_ENV)
        env.start()
        self.addCleanup(env.stop)

    def cell(self, live=True):
        async def host_request(verb, payload):
            self.asked.append((verb, payload))
            reply = self.replies[verb]
            if "error" in reply:
                raise RuntimeError(reply["error"]["message"])
            return bridged(reply["result"])
        sys.modules["rlm"] = kernel(host_request, live)
        return yi.session()

    def test_each_recorded_reply_and_handler_refusal_reads_in_a_cell_as_over_host(self):
        """Only the -32002 refusals a handler answers are compared: the wait cap (-32000), a bad
        payload (-32602) and the client-only rules (-32001) are ACP's own and never run in a cell."""
        s, seen, held = self.cell(), set(), set()
        self.assertIsInstance(s, yi.Cell)
        for verb, payload, reply in recorded(LATEST):
            if "result" not in reply and reply["error"]["code"] != -32002:
                continue
            self.replies[verb], outer = reply, _core.Core({"cwd": "/scratch"})
            try:
                there = answered(outer, outer.host(verb, payload or {}, "Value"), reply)[0]
            except yi.Failed as refused:
                there = ("refused", str(refused))
            try:
                here = asyncio.run(s.pipe.run(s._core.host(verb, payload or {}, "Value")))
            except yi.OutsideOnly as refused:
                held.add(verb)
                self.assertIn("apex/yi#2523", str(refused))
                continue
            except yi.Failed as refused:
                here = ("refused", str(refused))
            self.assertEqual((here, self.asked[-1]), (there, (verb, payload or {})), verb)
            seen.add(verb)
        # The bridge loses only a reply's top-level `status`: of every recorded reply, a goal's alone has
        # one, and every goal verb is refused in a cell; nested rows (a job's, a child's) keep theirs.
        damaged = {verb for verb, _, reply in recorded(LATEST) if "status" in (reply.get("result") or {})}
        self.assertEqual((held, damaged), ({"goal.get", "goal.create", "goal.update"}, {"goal.create", "goal.update"}))
        self.assertTrue({"rlm.run", "rlm.result", "tree.fork", "tree.diff", "memory.save", "memory.read"} <= seen)

    def test_what_only_a_client_outside_can_do_is_refused_before_anything_is_sent(self):
        s = self.cell()
        calls = {"prompt": lambda: s.prompt("hi"), "start": lambda: s.start("hi", schema=dict),
                 "stats": s.stats, "run": lambda: yi.run("hi"), "ask": lambda: yi.ask("hi"),
                 "connect": yi.connect, "kill": s.kill, "goal": s.goal}
        said = {}
        for name, call in calls.items():
            with self.subTest(name), self.assertRaises(yi.OutsideOnly) as refused:
                asyncio.run(call())
            said[name] = str(refused.exception)
        self.assertIn("start a child instead", said["prompt"])
        self.assertTrue(said["stats"].startswith("_yi/stats: a program inside Yi reaches its session"), said)
        for options in ({"model": "faux/faux-1"}, {"cwd": "."}, {"tools": []}, {"approve": "yolo"}, {"id": "x"},
                        {"scope": "docs/**"}, {"deny_url": ["https://x.test"]}):
            with self.subTest(options), self.assertRaises(yi.OutsideOnly) as refused:
                yi.session(**options)
            self.assertIn(f"{next(iter(options))}=: it picks or launches a session", str(refused.exception))
        self.assertEqual(self.asked, [])

    def test_no_client_starts_a_yi_acp_or_joins_a_daemon_from_a_cell(self):
        self.cell()
        socket = str(pathlib.Path.cwd() / "nowhere.sock")
        starts = {"blocking session": lambda: yi_sdk.Yi(bin="/nowhere/yi").session(),
                  "blocking ask": lambda: yi_sdk.ask("hi", bin="/nowhere/yi"),
                  "blocking daemon": lambda: yi_sdk.Daemon(socket).session(),
                  "blocking connect": lambda: yi_sdk.connect(socket),
                  "async session": lambda: yi.Yi(bin="/nowhere/yi").session(),
                  "async run": lambda: asyncio.run(yi.Yi(bin="/nowhere/yi").run("hi")),
                  "async daemon": lambda: asyncio.run(yi.Daemon(socket).session()._open()),
                  "async daemon sessions": lambda: asyncio.run(yi.Daemon(socket).sessions())}
        for name, start in starts.items():
            with self.subTest(name), self.assertRaises(yi.OutsideOnly) as refused:
                start()
            self.assertIn("uses `yi_sdk.aio.session()` with no arguments", str(refused.exception))

    def test_an_rlm_module_outside_yis_own_kernel_leaves_the_outside_client(self):
        foreign = mock.patch.dict(os.environ)
        foreign.start()
        self.addCleanup(foreign.stop)
        for stub, env in ((kernel(print, live=False), KERNEL_ENV), (types.SimpleNamespace(host_request=print),
                                                                      KERNEL_ENV), (kernel(print), {})):
            sys.modules["rlm"] = stub
            os.environ.pop("RLM_CONTEXT_VALUE_CAP", None)
            os.environ.update(env)
            with self.subTest(stub=stub, env=env):
                s = yi.session(bin="/nowhere/yi", cwd=".")
                self.assertEqual((type(s), s._core.cwd), (yi.Session, str(pathlib.Path.cwd())))


if __name__ == "__main__":
    unittest.main()
