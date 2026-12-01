"""The Answer's truthiness and require(), callbacks, the binary path, both twins' surface, and the
generated wire classes."""
import json, os, pathlib, sys, unittest
from unittest import mock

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


class Launch(unittest.TestCase):
    def test_a_session_directory_and_a_deadline_are_launch_flags_a_daemon_session_refuses(self):
        args = yi_sdk._core.argv("/bin/yi", {"session_dir": pathlib.Path("/s"), "deadline_s": 90.5})
        self.assertEqual(args[args.index("--session-dir") + 1:args.index("--session-dir") + 2], ["/s"])
        self.assertEqual(args[args.index("--deadline") + 1:args.index("--deadline") + 2], ["90"])
        yi_sdk._core.check({"session_dir": "/s", "deadline_s": 90}, False)
        for word, door in (("session_dir", "session directory"), ("deadline_s", "--deadline")):
            with self.assertRaises(yi_sdk.NotYet) as raised:
                yi_sdk._core.check({word: 1}, True)
            self.assertIn(door, str(raised.exception))

    def test_a_deadline_under_a_second_is_refused_before_anything_starts(self):
        for secs in (0, 0.5, -3, float("inf"), "60"):
            with self.assertRaises(ValueError, msg=secs):
                yi_sdk._core.check({"deadline_s": secs}, False)
        self.assertIn("--headless", yi_sdk._core.argv("/bin/yi", {"unattended": True}))
        with self.assertRaises(yi_sdk.NotYet):
            yi_sdk._core.check({"unattended": True}, True)

    def test_the_tree_kill_signals_only_groups_its_listing_still_names(self):
        own, killed = os.getpgrp(), []
        listed = {500: (500, "A"), 501: (500, "A"), 600: (600, "B"), 700: (700, "C"), 1: (1, "D"), own: (own, "E")}
        with mock.patch.object(yi_sdk, "_tree", lambda pid: listed), \
                mock.patch.object(yi_sdk, "_started", lambda pid: {600: "B", 700: "reused", 1: "D", own: "E"}.get(pid)), \
                mock.patch.object(yi_sdk.os, "killpg", lambda group, sig: killed.append(group)):
            yi_sdk.kill_tree(500, lambda: False, lambda: None)
        self.assertEqual(sorted(killed), [500, 500, 600, 600], "a reused group, group 1 or this program's own group was signalled")
        with mock.patch.object(yi_sdk, "_tree", lambda pid: None), \
                mock.patch.object(yi_sdk.os, "killpg", lambda group, sig: killed.append(group)), self.assertWarns(UserWarning) as said:
            yi_sdk.kill_tree(500, lambda: False, lambda: None)
        self.assertIn("ps", str(said.warning))

    def test_a_group_started_after_the_first_listing_is_stopped_and_killed(self):
        listings, sent = iter([{500: (500, "A")}, {500: (500, "A"), 501: (501, "B")}, {500: (500, "A"), 501: (501, "B")}]), []
        with mock.patch.object(yi_sdk, "_tree", lambda pid: next(listings)), mock.patch.object(yi_sdk, "_started", lambda pid: "B"), \
                mock.patch.object(yi_sdk.os, "killpg", lambda group, sig: sent.append((group, sig))):
            yi_sdk.kill_tree(500, lambda: False, lambda: None)
        kill = yi_sdk.signal.SIGKILL
        self.assertEqual(sorted(g for g, sig in sent if sig == kill), [500, 501], "a group born after the first listing escaped")
        self.assertLess(sent.index((501, yi_sdk.signal.SIGSTOP)), sent.index((500, kill)), "the tree was killed before it was still")

    def test_env_is_the_childs_whole_environment_and_home_still_sets_its_home(self):
        self.assertEqual(yi_sdk.Yi(env={"ONLY": "1"}, home="/h").env(), {"ONLY": "1", "HOME": "/h"})
        self.assertEqual(yi_sdk.Yi().env(), dict(os.environ))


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
            pipe.r = stdout
            return await pipe.do(("read",))
        self.assertEqual(len(asyncio.run(main())["big"]), 200_000)

    def test_the_async_twin_exports_every_public_name(self):
        self.assertLessEqual(set(yi_sdk.__all__), set(yi_sdk.aio.__all__))
        for name in yi_sdk.aio.__all__:
            self.assertTrue(hasattr(yi_sdk.aio, name), name)


class GeneratedWire(unittest.TestCase):
    def test_the_committed_module_is_what_the_lock_gives(self):
        lock = json.loads(gen_wire.LOCK.read_text())
        self.assertEqual(gen_wire.OUT.read_text(), gen_wire.render(lock, gen_wire.KWARGS.read_text()))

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
