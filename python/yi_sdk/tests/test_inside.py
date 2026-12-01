"""`yi_sdk.aio` in a cell of Yi's kernel, with no binary: a stand-in `rlm` answers each verb with the
reply the binary recorded for it over `_yi/host` (crates/types/tests/fixtures/acp/host)."""
import asyncio, pathlib, sys, types, unittest

import yi_sdk.aio as yi
from yi_sdk import _core
from test_host import answered, recorded, HOST

LATEST = HOST.with_name("host-v8.jsonl")


def kernel(host_request, live=True):
    """A stand-in for the kernel's `rlm` module: its comm class, its shell, its host channel."""
    shell = types.SimpleNamespace(kernel=object() if live else None)
    return types.SimpleNamespace(Comm=object, get_ipython=lambda: shell, host_request=host_request)


class Inside(unittest.TestCase):
    def setUp(self):
        self.asked, self.replies = [], {}
        self.addCleanup(sys.modules.pop, "rlm", None)

    def cell(self, live=True):
        async def host_request(verb, payload):
            self.asked.append((verb, payload))
            reply = self.replies[verb]
            if "error" in reply:
                raise RuntimeError(reply["error"]["message"])
            return reply["result"]
        sys.modules["rlm"] = kernel(host_request, live)
        return yi.session()

    def test_each_offered_verb_rides_the_cell_channel_and_reads_as_it_does_outside(self):
        s, seen = self.cell(), set()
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
            except yi.Failed as refused:
                here = ("refused", str(refused))
            self.assertEqual((here, self.asked[-1]), (there, (verb, payload or {})), verb)
            seen.add(verb)
        self.assertTrue({"rlm.run", "rlm.result", "tree.fork", "tree.diff", "memory.save", "memory.read"} <= seen)

    def test_what_only_a_client_outside_can_do_is_refused_before_anything_is_sent(self):
        s = self.cell()
        calls = {"prompt": lambda: s.prompt("hi"), "start": lambda: s.start("hi", schema=dict),
                 "stats": s.stats, "run": lambda: yi.run("hi"), "ask": lambda: yi.ask("hi"),
                 "connect": yi.connect, "kill": s.kill}
        said = {}
        for name, call in calls.items():
            with self.subTest(name), self.assertRaises(yi.OutsideOnly) as refused:
                asyncio.run(call())
            said[name] = str(refused.exception)
        self.assertIn("start a child instead", said["prompt"])
        self.assertTrue(said["stats"].startswith("_yi/stats: a program inside Yi reaches its session"), said)
        for options in ({"model": "faux/faux-1"}, {"cwd": "."}, {"tools": []}, {"approve": "yolo"}, {"id": "x"}):
            with self.subTest(options), self.assertRaises(yi.OutsideOnly) as refused:
                yi.session(**options)
            self.assertIn(f"{next(iter(options))}=: it picks or launches a session", str(refused.exception))
        self.assertEqual(self.asked, [])

    def test_an_rlm_module_without_a_live_kernel_leaves_the_outside_client(self):
        for stub in (kernel(print, live=False), types.SimpleNamespace(host_request=print)):
            sys.modules["rlm"] = stub
            with self.subTest(stub):
                s = yi.session(bin="/nowhere/yi", cwd=".")
                self.assertEqual((type(s), s._core.cwd), (yi.Session, str(pathlib.Path.cwd())))


if __name__ == "__main__":
    unittest.main()
