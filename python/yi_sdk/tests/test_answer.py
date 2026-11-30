"""The Answer's truthiness and require(), callbacks, the binary path, both twins' surface, and the
generated wire classes."""
import json, os, pathlib, sys, unittest

import yi_sdk

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import gen_wire  # noqa: E402


def answer(final, text="done"):
    return yi_sdk.Answer(text, final, None, 0.0, "s")


class AnswerShape(unittest.TestCase):
    def test_only_a_clean_stop_is_true(self):
        self.assertTrue(answer("stop"))
        for final in ("no_answer", "error", "denied", "asked"):
            self.assertFalse(answer(final), final)

    def test_require_raises_for_every_other_ending_and_carries_the_answer(self):
        clean = answer("stop")
        self.assertIs(clean.require(), clean)
        for final in ("no_answer", "error", "denied", "asked"):
            with self.assertRaises(yi_sdk.Failed) as raised:
                answer(final).require()
            self.assertEqual(raised.exception.answer.final, final)
            self.assertIn(final, str(raised.exception))

    def test_str_is_the_text(self):
        self.assertEqual(str(answer("stop", "héllo")), "héllo")


class Callbacks(unittest.TestCase):
    def test_only_an_allow_allows_and_always_is_the_rule(self):
        table = [(yi_sdk.ALLOW, "allow_once"), (True, "allow_once"), (yi_sdk.ALWAYS, "allow_always"),
                 (yi_sdk.DENY, "reject_once"), (False, "reject_once"), (None, "reject_once"),
                 ("allow_once", "reject_once"), (1, "reject_once")]
        for choice, option in table:
            self.assertEqual(yi_sdk._core.verdict(choice), option, choice)

    def test_the_default_launches_in_yis_auto_mode_never_yolo(self):
        args = yi_sdk._core.argv("/bin/yi", {})
        self.assertIn("--auto", args)
        self.assertNotIn("--yolo", args)
        self.assertIn("--confirm", yi_sdk._core.argv("/bin/yi", {"approve": lambda call: True}))


class Binary(unittest.TestCase):
    def test_a_relative_binary_is_made_absolute_against_the_programs_directory(self):
        found = yi_sdk.Yi(bin="bin/yi").binary()
        self.assertEqual(found, str(pathlib.Path.cwd() / "bin" / "yi"))

    def test_a_relative_path_search_result_is_refused(self):
        saved, os_env = yi_sdk.shutil.which, dict(os.environ)
        os.environ.pop("YI_BIN", None)
        yi_sdk.shutil.which = lambda name: "./yi"
        try:
            with self.assertRaises(FileNotFoundError):
                yi_sdk.Yi().binary()
        finally:
            yi_sdk.shutil.which = saved
            os.environ.clear()
            os.environ.update(os_env)


class TwinSurface(unittest.TestCase):
    def test_the_async_twin_reads_a_line_longer_than_any_stream_limit(self):
        import asyncio

        async def main():
            stdout = asyncio.StreamReader(limit=1024)
            stdout.feed_data(json.dumps({"big": "x" * 200_000}).encode() + b"\n")
            stdout.feed_eof()
            pipe = yi_sdk.aio.Pipe.__new__(yi_sdk.aio.Pipe)
            pipe.proc = type("Proc", (), {"stdout": stdout})()
            return await pipe.do(("read",))
        self.assertEqual(len(asyncio.run(main())["big"]), 200_000)

    def test_the_async_twin_exports_every_public_name(self):
        self.assertLessEqual(set(yi_sdk.__all__), set(yi_sdk.aio.__all__))
        for name in yi_sdk.aio.__all__:
            self.assertTrue(hasattr(yi_sdk.aio, name), name)


class GeneratedWire(unittest.TestCase):
    def test_the_committed_module_is_what_the_lock_gives(self):
        lock = json.loads(gen_wire.LOCK.read_text())
        self.assertEqual(gen_wire.OUT.read_text(), gen_wire.render(lock))

    def test_a_recorded_event_decodes_by_the_locked_wire_names(self):
        raw = next(json.loads(line)["frame"]["params"]["update"]["event"]
                   for line in (HERE / "fixtures/permission_denied.jsonl").read_text().splitlines()
                   if '"tool_execution_end"' in line)
        ev = yi_sdk._core.decode("AgentEvent", raw)
        self.assertIsInstance(ev, yi_sdk.AgentEvent.ToolExecutionEnd)
        self.assertEqual((ev.tool_call_id, ev.tool_name, ev.is_error), ("c1", "write", True))
        self.assertIsInstance(ev.result.content[0], yi_sdk._wire.Content.Text)


if __name__ == "__main__":
    unittest.main()
