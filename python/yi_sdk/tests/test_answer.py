"""The Answer's truthiness and require(), callbacks, the binary path, both twins' surface, and the
generated wire classes."""
import asyncio, json, os, pathlib, queue, subprocess, sys, tempfile, time, types, unittest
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

    def test_leftovers_are_the_records_running_children_in_list_subagents_rows(self):
        recorded = HERE.parents[2] / "crates/types/tests/fixtures/acp/turn/idle-leftovers-v1.jsonl"
        turn = json.loads(recorded.read_text())["params"]["update"]["_meta"]["yi"]["turn"]
        state = yi_sdk._core.TurnState({}, "s")
        state.record, state.text = turn, "root one"
        left = state.end().leftovers
        self.assertEqual([(type(row).__name__, row.session_name, row.status) for row in left],
                         [("HostSubagent", "b", "running")])
        state = yi_sdk._core.TurnState({}, "s")
        state.record, state.text = {k: v for k, v in turn.items() if k != "leftovers"}, "root one"
        self.assertEqual(state.end().leftovers, ())

    def test_str_is_the_text(self):
        self.assertEqual(str(answer("stop", "héllo")), "héllo")


class CheckWord(unittest.TestCase):
    """`check=`: the commands sent, how a recorded loop's release reads, and the daemon's refusal."""

    def test_check_takes_one_command_or_a_list_and_refuses_anything_else(self):
        self.assertEqual(yi_sdk._core.checks("cargo test"), ["cargo test"])
        self.assertEqual(yi_sdk._core.checks(("a", "b")), ["a", "b"])
        self.assertEqual(yi_sdk._core.checks(None), [])
        for wrong in (3, [1], {"cargo": "test"}, b"cargo test"):
            with self.assertRaises(TypeError, msg=repr(wrong)):
                yi_sdk._core.checks(wrong)
        with self.assertRaises(ValueError):
            yi_sdk._core.checks(["cargo test", " "])

    def test_the_commands_ride_the_prompts_own_meta_beside_its_schema(self):
        sent = []
        gen = yi_sdk._core.Core({}).prompt("go", {"type": "object"}, ["just lane a", "just lane b"])
        try:
            effect = next(gen)
            while True:
                sent.append(effect)
                effect = gen.send(True)
        except StopIteration:
            pass
        frame = json.loads(sent[0][1])
        self.assertEqual(frame["params"]["_meta"], {"yi": {"schema": {"type": "object"},
                                                           "check": ["just lane a", "just lane b"]}})

    def test_a_recorded_release_types_the_check_and_only_green_keeps_a_clean_stop(self):
        recorded = HERE.parents[2] / "crates/types/tests/fixtures/acp/turn/idle-check-v1.jsonl"
        ends = []
        for line in recorded.read_text().splitlines():
            state = yi_sdk._core.TurnState({}, "s")
            state.record, state.text, state.check = json.loads(line)["params"]["update"]["_meta"]["yi"]["turn"], "done", ["x"]
            a = state.end()
            self.assertIsInstance(a.check, yi_sdk.CheckRelease)
            ends.append((a.final, bool(a), a.check.kind, a.check.reprompts, a.check.cap, a.check.cut is not None))
        self.assertEqual(ends, [("stop", True, "green", 1, 3, False), ("check_red", False, "cap", 3, 3, True)])

    def test_a_check_with_no_record_never_reads_as_green(self):
        state = yi_sdk._core.TurnState({}, "s")
        state.text, state.check = "done", ["cargo test"]
        a = state.end()
        self.assertEqual((a.final, a.check), ("error", None))
        self.assertIn("did not run the check", a.error)

    def test_a_daemon_session_raises_not_yet_before_sending_anything(self):
        core = yi_sdk._core.Core({}, attached=True)
        with self.assertRaises(yi_sdk.NotYet) as raised:
            next(core.start("go", None, "cargo test"))
        self.assertIn("daemon's authority", str(raised.exception))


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


# Starts one command in a group of its own, and on stdin's end, as the kill asks, a late one; "quit" then exits.
CHILD = """import subprocess, sys, time
sleep = lambda: subprocess.Popen([sys.executable, "-c", "import time; time.sleep(60)"], process_group=0).pid
note = lambda pid: open(sys.argv[1], "a").write(f"{pid} ")
note(sleep())
sys.stdin.read()
note(sleep())
if sys.argv[2] == "quit":
    sys.exit(0)
time.sleep(60)
"""


def state(pid):
    """A process's state letter (Z for a zombie, T when stopped), or None once it is gone."""
    if os.path.isdir("/proc/self"):
        try:
            with open(f"/proc/{pid}/stat") as stat:
                return stat.read().rpartition(")")[2].split()[0]
        except OSError:
            return None
    return subprocess.run(["ps", "-o", "stat=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()[:1] or None


class Launch(unittest.TestCase):
    def test_a_deadline_rides_a_daemon_sessions_new_and_its_directory_is_refused(self):
        args = yi_sdk._core.argv("/bin/yi", {"session_dir": pathlib.Path("/s"), "deadline_s": 90.5})
        self.assertEqual(args[args.index("--session-dir") + 1:args.index("--session-dir") + 2], ["/s"])
        self.assertEqual(args[args.index("--deadline") + 1:args.index("--deadline") + 2], ["90"])
        yi_sdk._core.check({"session_dir": "/s", "deadline_s": 90}, False)
        with self.assertRaises(yi_sdk.NotYet) as raised:
            yi_sdk._core.check({"session_dir": 1}, True)
        self.assertIn("session directory", str(raised.exception))
        # Dies with a fractional deadline sent on, or the word dropped from a daemon session's `session/new`.
        self.assertEqual(yi_sdk._core.Core({"deadline_s": 90.5}, attached=True).launch(), {"deadlineS": 90})

    def test_scope_and_the_wall_are_repeated_launch_flags_and_a_daemon_sessions_words(self):
        words = {"scope": "evals/**", "deny_write": ["secrets", pathlib.Path("keys")], "deny_read": (),
                 "deny_url": ["https://x.test/a", "local://notes"]}
        yi_sdk._core.check(words, False)
        args = yi_sdk._core.argv("/bin/yi", words)
        flags = [(f, v) for f, v in zip(args, args[1:]) if f in ("--scope", "--deny-write", "--deny-read", "--deny-url")]
        self.assertEqual(flags, [("--scope", "evals/**"), ("--deny-write", "secrets"), ("--deny-write", "keys"),
                                 ("--deny-url", "https://x.test/a"), ("--deny-url", "local://notes")])
        for wrong in (3, [b"secrets"], {"a": 1}):
            with self.assertRaises(TypeError, msg=wrong):
                yi_sdk._core.check({"deny_read": wrong}, False)
        # Dies with a narrowing word dropped from a daemon session's `session/new`, or an empty one sent.
        self.assertEqual(yi_sdk._core.Core(words, attached=True).launch(),
                         {"scope": ["evals/**"], "denyWrite": ["secrets", "keys"],
                          "denyUrl": ["https://x.test/a", "local://notes"]})

    def test_allow_name_and_tokens_are_launch_flags_and_a_daemon_sessions_words(self):
        # Dies with a word sent as anything but its own `yi acp` flag, or a bad value let through to Yi.
        words = {"allow": ["write write docs/**", "bash git status*"], "name": "Release notes", "tokens": 4000}
        yi_sdk._core.check(words, False)
        args = yi_sdk._core.argv("/bin/yi", words)
        flags = [(f, v) for f, v in zip(args, args[1:]) if f in ("--allow", "--name", "--tokens")]
        self.assertEqual(flags, [("--allow", "write write docs/**"), ("--allow", "bash git status*"),
                                 ("--name", "Release notes"), ("--tokens", "4000")])
        self.assertEqual(yi_sdk._core.argv("/bin/yi", {"allow": "bash ls"})[2:4], ["--allow", "bash ls"])
        for word, wrong, error in (("tokens", 0, ValueError), ("tokens", True, ValueError), ("tokens", 1.5, ValueError),
                                   ("tokens", "5", ValueError), ("name", "", ValueError), ("allow", 3, TypeError)):
            with self.assertRaises(error, msg=(word, wrong)):
                yi_sdk._core.check({word: wrong}, False)
        yi_sdk._core.check({"tokens": 1}, False)
        self.assertEqual(yi_sdk._core.Core({**words, "system": "Be terse."}, attached=True).launch(),
                         {"allow": words["allow"], "name": "Release notes", "tokens": 4000, "system": "Be terse."})

    def test_a_name_on_a_reopened_session_is_refused_before_anything_is_sent(self):
        for sid, last in (("01a22c77-1fb2-7db3-a378-fde3760811a5", False), ("Release notes", False), (None, True)):
            with self.assertRaises(ValueError, msg=(sid, last)) as raised:
                next(yi_sdk._core.Core({"name": "Renamed"}).open(sid, last))
            self.assertIn("name= names a new session", str(raised.exception))

    def test_isolation_is_a_launch_flag_and_a_daemon_session_takes_no_container(self):
        # Dies with the word dropped, a container root refused before yi sees it, or one sent to a daemon.
        for word in ("worktree", "none", "container:alpine"):
            yi_sdk._core.check({"isolation": word}, False)
            args = yi_sdk._core.argv("/bin/yi", {"isolation": word})
            self.assertEqual(args[args.index("--isolation") + 1], word)
        self.assertNotIn("--isolation", yi_sdk._core.argv("/bin/yi", {"here": True}))
        with self.assertRaises(TypeError):
            yi_sdk._core.check({"isolation": True}, False)
        with self.assertRaises(ValueError) as unknown:
            yi_sdk._core.check({"isolation": "bogus"}, False)
        self.assertIn("takes \"none\", \"worktree\" or \"container:<image>\", not 'bogus'", str(unknown.exception))
        self.assertEqual(yi_sdk._core.Core({"isolation": "worktree", "here": True}, attached=True).launch(),
                         {"isolation": "worktree", "here": True})
        with self.assertRaises(yi_sdk.NotYet) as attached:
            yi_sdk._core.check({"isolation": "container:alpine"}, True)
        self.assertIn("a daemon session takes no container", str(attached.exception))

    def test_a_wall_yi_acp_refuses_raises_wall_refused_and_any_other_failure_stays_failed(self):
        # Dies with a launch refusal read as a generic failure: a program cannot tell "git already holds the file"
        # from a crash. The lines are the ones `yi acp` writes (crates/cli/tests/launch_wall.rs pins them).
        for said in ("error: the launch wall: deny_read cannot wall /r/README.md: it is tracked in the index [refusal:config]\n",
                     "error: the launch wall: this session's narrowing holds --scope evals/**, and this reopen's --scope widens it: src/**. A session's narrowing holds for its life; start a new session to work wider [refusal:config]\n",
                     "session/resume: this session holds a launch narrowing, and this reopen holds less of it: --scope evals/**\n"):
            raised = yi_sdk.with_tail(yi_sdk.Failed("initialize: yi acp closed its stream"), [said])
            self.assertIsInstance(raised, yi_sdk.WallRefused, said)
            self.assertIn(said.strip(), str(raised))
        other = yi_sdk.with_tail(yi_sdk.Failed("initialize: yi acp closed its stream"), ["error: no model configured\n"])
        self.assertIs(type(other), yi_sdk.Failed)

    def test_a_deadline_under_a_second_is_refused_before_anything_starts(self):
        for secs in (0, 0.5, -3, float("inf"), "60"):
            with self.assertRaises(ValueError, msg=secs):
                yi_sdk._core.check({"deadline_s": secs}, False)
        self.assertIn("--headless", yi_sdk._core.argv("/bin/yi", {"unattended": True}))
        with self.assertRaises(yi_sdk.NotYet):
            yi_sdk._core.check({"unattended": True}, True)

    def test_the_tree_kill_signals_only_groups_holding_the_childs_processes(self):
        own, sent = os.getpgrp(), []
        # pid: (parent, group, session, start); 800 was re-parented to 1 but kept the child's session.
        table = {500: (9, 500, 500, "A"), 501: (500, 600, 500, "B"), 700: (1, 700, 999, "C"), 800: (1, 800, 500, "D"),
                 1: (0, 1, 1, "E"), 900: (500, own, 500, "F")}
        with mock.patch.object(yi_sdk, "_table", lambda secs: table), \
                mock.patch.object(yi_sdk.os, "killpg", lambda group, sig: sent.append((group, sig))):
            yi_sdk.kill_tree(500, lambda: False, lambda: None)
        self.assertEqual(sorted(g for g, sig in sent if sig == yi_sdk.signal.SIGKILL), [500, 600, 800],
                         "another session's group, group 1 or this program's own group was signalled, or a re-parented one missed")
        sent.clear()
        with mock.patch.object(yi_sdk, "_table", lambda secs: None), \
                mock.patch.object(yi_sdk.os, "killpg", lambda group, sig: sent.append(group)), self.assertWarns(UserWarning) as said:
            yi_sdk.kill_tree(500, lambda: False, lambda: None)
        self.assertIn("ps", str(said.warning))
        self.assertEqual(sent, [500])

    def test_a_group_started_after_the_first_listing_is_stopped_and_killed(self):
        child, late = {500: (9, 500, 500, "A")}, {501: (500, 501, 500, "B")}
        listings, sent = iter([child, child, {**child, **late}, {**child, **late}]), []
        with mock.patch.object(yi_sdk, "_table", lambda secs: next(listings)), \
                mock.patch.object(yi_sdk.os, "killpg", lambda group, sig: sent.append((group, sig))):
            yi_sdk.kill_tree(500, lambda: False, lambda: None)
        kill = yi_sdk.signal.SIGKILL
        self.assertEqual(sorted(g for g, sig in sent if sig == kill), [500, 501], "a group born after the first listing escaped")
        self.assertLess(sent.index((501, yi_sdk.signal.SIGSTOP)), sent.index((500, kill)), "the tree was killed before it was still")

    def test_a_listing_that_fails_partway_leaves_no_group_stopped(self):
        stop, kill = yi_sdk.signal.SIGSTOP, yi_sdk.signal.SIGKILL
        tree = {500: (9, 500, 500, "A"), 501: (500, 501, 500, "B")}
        for failure in (None, KeyboardInterrupt()):
            calls, sent = iter([tree, tree, failure]), []

            def listing(secs):
                got = next(calls)
                if isinstance(got, BaseException):
                    raise got
                return got
            with mock.patch.object(yi_sdk, "_table", listing), mock.patch.object(yi_sdk.os, "killpg", lambda g, sig: sent.append((g, sig))), \
                    self.assertWarns(UserWarning) if failure is None else self.assertRaises(KeyboardInterrupt):
                yi_sdk.kill_tree(500, lambda: False, lambda: None)
            stopped = {g for g, sig in sent if sig == stop}
            self.assertEqual(stopped, {500, 501}, failure)
            self.assertTrue(stopped <= {g for g, sig in sent if sig == kill}, f"{failure!r} left a stopped group: {sent}")
        for raised in (OSError("fork failed"), yi_sdk.subprocess.TimeoutExpired("ps", 5)):
            with mock.patch.object(yi_sdk.os.path, "isdir", lambda path: False), \
                    mock.patch.object(yi_sdk.subprocess, "run", mock.Mock(side_effect=raised)):
                self.assertIsNone(yi_sdk._table(5), raised)

    def test_a_listing_that_never_settles_is_bounded(self):
        born = iter(range(10**8, 10**9))  # never this program's own group
        grows = lambda secs: {500: (9, 500, 500, "A"), (n := next(born)): (500, n, 500, "B")}
        began = time.monotonic()
        with mock.patch.object(yi_sdk, "_table", grows), mock.patch.object(yi_sdk.os, "killpg", lambda g, sig: None), \
                self.assertWarns(UserWarning):
            yi_sdk.kill_tree(500, lambda: False, lambda: None, grace=0, bound=0.3)
        self.assertLess(time.monotonic() - began, 2)

    def test_a_proc_stat_line_is_read_after_the_last_parenthesis(self):
        line = "4242 (a) b (c)) S 4000 4100 4000 0 -1 4194304 1 0 0 0 0 0 0 0 20 0 1 0 987654 1 1\n"
        with mock.patch.object(yi_sdk.os.path, "isdir", lambda path: True), \
                mock.patch.object(yi_sdk.os, "listdir", lambda path: ["4242", "self"]), \
                mock.patch("builtins.open", mock.mock_open(read_data=line)):
            self.assertEqual(yi_sdk._table(5), {4242: (4000, 4100, 4000, "987654")})

    def test_a_kill_that_fails_still_ends_the_sessions_reads(self):
        pipe = types.SimpleNamespace(proc=mock.Mock(pid=500, **{"poll.return_value": None}), reaper=mock.Mock(), lines=queue.Queue())
        with mock.patch.object(yi_sdk, "kill_tree", mock.Mock(side_effect=KeyboardInterrupt)), self.assertRaises(KeyboardInterrupt):
            yi_sdk._end(pipe)
        self.assertIsNone(pipe.lines.get_nowait())
        pipe.reaper.assert_called_once()

        async def killed():
            reader = asyncio.StreamReader()
            pipe = types.SimpleNamespace(proc=mock.Mock(pid=500, returncode=None), reaper=mock.Mock(), r=reader,
                                         close=mock.AsyncMock())
            with mock.patch.object(yi_sdk.aio, "kill_tree", mock.Mock(side_effect=OSError)), self.assertRaises(OSError):
                await yi_sdk.aio.Session.kill(types.SimpleNamespace(pipe=pipe))
            return reader.at_eof()
        self.assertTrue(asyncio.run(killed()), "the async twin's killed session kept waiting on its reads")

    def test_a_real_child_that_exits_in_the_grace_or_is_interrupted_leaves_nothing_behind(self):
        for how in ("quit", "interrupt"):
            with tempfile.TemporaryDirectory() as tmp:
                pids = pathlib.Path(tmp, "pids")
                proc = subprocess.Popen([sys.executable, "-c", CHILD, str(pids), how], stdin=subprocess.PIPE, start_new_session=True)
                while len(pids.read_text().split() if pids.exists() else ()) < 1:
                    time.sleep(0.02)
                table, calls = yi_sdk._table, []

                def listing(secs):
                    calls.append(secs)
                    if how == "interrupt" and len(calls) == 3:
                        raise KeyboardInterrupt
                    return table(secs)
                try:
                    with mock.patch.object(yi_sdk, "_table", listing):
                        yi_sdk.kill_tree(proc.pid, lambda: proc.poll() is None, proc.stdin.close, grace=1.0)
                except KeyboardInterrupt:
                    self.assertEqual(how, "interrupt")
                proc.wait(timeout=10)
                born = [int(p) for p in pids.read_text().split()]
                for pid in born:
                    self.addCleanup(lambda pid=pid: state(pid) and os.kill(pid, 9))
                self.assertEqual(len(born), 2, how)
                ends = time.monotonic() + 10
                while any(state(p) not in (None, "Z") for p in born) and time.monotonic() < ends:
                    time.sleep(0.05)
                self.assertEqual([(p, state(p)) for p in born if state(p) not in (None, "Z")], [], f"{how} left a process alive")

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
