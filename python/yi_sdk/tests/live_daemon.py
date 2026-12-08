"""Use cases 14 and 19 against a real `yi serve` the test starts on its own socket and home, its
model a loopback endpoint (gateway.py): one session, more than one client. Run by
crates/cli/tests/python_sdk.rs, like live_sdk.py."""
import asyncio, json, time, unittest

import yi_sdk as yi
import record
import live_sdk
from scratch import Served


def until_end(session, stop=yi.AgentEvent.AgentEnd):
    """The events of `session` up to and including the first `stop`."""
    seen = []
    for event in session.events():
        seen.append(event)
        if isinstance(event, stop):
            return seen
        if isinstance(event, yi.AgentEvent.AgentEnd):
            break
    raise AssertionError(f"the stream ended before a {stop.__name__}: {seen}")


def texts(events):
    return [e.delta for e in events if isinstance(e, yi.Text)]


def update(frame):
    return (frame.get("params") or {}).get("update") or {}


class Attach(Served):
    """Use cases 14 and 19 against a real `yi serve`: one session, more than one client. Every
    connect names the test's own socket."""

    def client(self):
        return yi.connect(self.socket)

    def raw(self):
        """A person's client, the way a console is: a raw client of the daemon."""
        person = record.Client(self.where, [], socket_path=self.socket)
        self.addCleanup(person.hang_up)
        person.call("initialize", {"protocolVersion": 2})
        return person

    def person(self, mode="ask"):
        """A person's session, which the program then joins."""
        person = self.raw()
        sid = person.call("session/new", {"cwd": str(self.repo), "mcpServers": []})["result"]["sessionId"]
        person.call("session/set_config_option", {"sessionId": sid, "configId": "mode", "type": "id", "value": mode})
        return person, sid

    def joins(self, sid):
        """A person joining the program's session."""
        person = self.raw()
        person.call("session/resume", {"sessionId": sid})
        return person

    def test_two_clients_on_one_session_both_see_a_turns_events(self):
        daemon = self.client()
        with daemon.session(cwd=self.repo) as one, daemon.session(one.id) as two:
            mine = list(one.start("hello both"))
            theirs = until_end(two)
        self.assertEqual((texts(mine), texts(theirs)), (["gateway: hello both"], ["gateway: hello both"]))

    def test_a_session_one_client_started_is_joined_by_id_and_by_its_exact_listed_name(self):
        with self.client().session(cwd=self.repo) as first:
            first.prompt("the first prompt")
        deadline = time.monotonic() + 10
        while self.client().sessions()[0].name == "the first prompt" and time.monotonic() < deadline:
            time.sleep(0.1)  # the daemon renames a session once Yi names it
        (row,) = self.client().sessions()
        self.assertEqual((row.id, row.cwd, row.state, row.attached), (first.id, str(self.repo), "idle", False))
        with self.client().session(first.id) as by_id, self.client().session(row.name) as by_name:
            self.assertEqual((by_id.id, by_name.id), (first.id, first.id))
            a = by_id.prompt("a prompt on a joined session")
        self.assertEqual((a.final, a.text, a.session), ("stop", "gateway: a prompt on a joined session", first.id))

    def test_a_name_two_sessions_share_raises_listing_both(self):
        for _ in range(2):
            with self.client().session(cwd=self.repo) as s:
                s.prompt("same words")
        deadline = time.monotonic() + 10
        while len({r.name for r in self.client().sessions()}) != 1 and time.monotonic() < deadline:
            time.sleep(0.1)
        rows = self.client().sessions()
        with self.assertRaises(yi.Failed) as raised:
            self.client().session(rows[0].name)
        self.assertTrue(all(r.id in str(raised.exception) for r in rows), str(raised.exception))

    def test_a_prompt_returns_its_own_answer_while_another_client_is_attached(self):
        with self.client().session(cwd=self.repo) as program:
            person = self.joins(program.id)
            person.ask(program.id, "the person's prompt")
            a = program.prompt("the program's prompt")
        self.assertEqual((a.text, a.final), ("gateway: the program's prompt", "stop"))

    def test_plain_prompts_one_run_takes_share_its_answer_and_schema_prompts_each_get_their_own(self):
        with self.client().session(cwd=self.repo, approve="yolo") as program, \
                self.client().session(program.id) as joined, self.client().session(program.id) as third:
            first = program.start("run sleep 2")
            for event in first:
                if isinstance(event, yi.ToolStart):
                    second = joined.start("the joined client's prompt")
            a, b = first.result(), second.result()
            first = program.start("run sleep 2")
            for event in first:
                if isinstance(event, yi.ToolStart):
                    two = joined.start('say {"n": 2}', schema={"type": "object", "required": ["n"]})
                    three = third.start('say {"n": 3}', schema={"type": "object", "required": ["n"]})
            c, d, e = first.result(), two.result(), three.result()
        self.assertEqual((a.final, b.final), ("stop", "stop"))
        self.assertEqual((a.text, a.usage), (b.text, b.usage), "one run took both plain prompts, so one record ends both")
        self.assertEqual([(x.final, x.value) for x in (c, d, e)], [("stop", None), ("stop", {"n": 2}), ("stop", {"n": 3})])

    def test_a_schema_prompt_sent_during_a_run_waits_for_a_run_of_its_own(self):
        with self.client().session(cwd=self.repo, approve="yolo") as program, \
                self.client().session(program.id) as joined:
            first = program.start("run sleep 2")
            for event in first:
                if isinstance(event, yi.ToolStart):
                    b = joined.prompt('say {"n": 1}', schema={"type": "object", "required": ["n"]})
            a = first.result()
        self.assertEqual((a.final, a.text, a.value), ("stop", "ran", None))
        self.assertEqual((b.final, b.value, b.text), ("stop", {"n": 1}, '{"n": 1}'))

    def test_a_daemon_queue_answers_its_own_run_a_persons_cancel_drops_it_and_a_cursor_catches_up(self):
        with self.client().session(cwd=self.repo, approve="yolo") as program:
            first = program.start("run until [ -f go ]; do sleep 0.05; done")
            next(e for e in first if isinstance(e, yi.ToolStart))
            queued = first.queue("say after")
            waiting = queued._state.queued
            (self.repo / "go").write_text("")
            a, b = first.result(timeout=30), queued.result(timeout=30)
            first_entry = next(program.events(since=0))
            (self.repo / "go").unlink()
            held = program.start("run until [ -f go ]; do sleep 0.05; done")
            next(e for e in held if isinstance(e, yi.ToolStart))
            queued = [held.queue("say never"), held.queue("say nor this")]
            person = self.joins(program.id)
            person.send({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": program.id}})
            cancelled = [t.result(timeout=30).final for t in (held, *queued)]
            (self.repo / "go").write_text("")
        self.assertEqual((waiting, a.text, b.text, b.final), (True, "ran", "after", "stop"))
        self.assertIsInstance(first_entry, yi.Stored)
        self.assertEqual(cancelled, ["cancelled", "dropped", "dropped"], "a person's cancel drops the program's queue")

    def test_the_persons_ask_is_never_judged_and_the_programs_own_ask_is(self):
        calls = []
        with self.client().session(cwd=self.repo, approve=lambda c: calls.append(c) or yi.DENY) as program:
            person = self.joins(program.id)
            person.ask(program.id, "run echo person-owned")
            until_end(program, yi.AgentEvent.PermissionRequested)
            (pending,) = program.pending()
            time.sleep(0.5)
            self.assertEqual(program.pending(), (pending,), "the program answered the person's ask")
            self.assertEqual(calls, [], "the person's ask reached the program's function")
            record.answered(person, "reject_once", "person-owned")
            until_end(program)
            a = program.prompt("run touch made")
        self.assertEqual([(c.tool, c.args) for c in calls], [("bash", {"command": "touch made"})])
        self.assertEqual((a.final, [d.call.args for d in a.denied]), ("denied", [{"command": "touch made"}]))
        self.assertFalse((self.repo / "made").exists())

    def test_a_joined_programs_watch_leaves_the_persons_ask(self):
        person, sid = self.person()
        with self.client().session(sid) as watcher:
            person.ask(sid, "run touch left")
            until_end(watcher, yi.AgentEvent.PermissionRequested)
            (pending,) = watcher.pending()
            time.sleep(0.5)
            self.assertEqual(watcher.pending(), (pending,), "the ask was answered while the program watched")
            self.assertEqual((pending.tool, pending.args), ("bash", {"command": "touch left"}))
        self.assertFalse((self.repo / "left").exists())

    def test_a_programs_host_ask_reaches_its_own_approve_and_no_other_client(self):
        calls = []
        person, sid = self.person()
        touch = f"touch '{self.repo / 'armed'}'"
        with self.client().session(sid, approve=lambda c: calls.append(c.args) or yi.DENY) as program:
            with self.assertRaises(yi.Failed) as denied:
                program.watch(touch, every="1h")
            left = program.watchers()
        listed = person.call("_yi/pending", {"sessionId": sid})["result"]["requests"]
        heard = [e["frame"] for e in person.log if e["dir"] == "in"
                 and e["frame"].get("method") == "session/request_permission"]
        self.assertIn("Permission denied", str(denied.exception))
        self.assertEqual((calls, left, listed, heard), ([{"command": touch}], (), [], []))

    def test_a_queued_turns_cancel_refuses_and_a_prompt_behind_a_cancelled_run_waits_for_the_next(self):
        with self.client().session(cwd=self.repo, approve="yolo") as program:
            person = self.joins(program.id)
            person.ask(program.id, "run sleep 2")
            person.until(lambda f: (update(f).get("event") or {}).get("type") == "tool_execution_start")
            turn = program.start("behind the person")
            with self.assertRaises(yi.Failed) as raised:
                turn.cancel()
            self.assertIn("queued behind another run", str(raised.exception))
            self.assertEqual((turn.result().final, turn.result().text), ("stop", "gateway: behind the person"))
            person.ask(program.id, "run sleep 3")
            person.until(lambda f: (update(f).get("event") or {}).get("type") == "tool_execution_start")
            turn = program.start("queued behind the person")
            with self.assertRaises(yi.Failed):
                turn.cancel()
            person.send({"jsonrpc": "2.0", "id": "c1", "method": "session/cancel", "params": {"sessionId": program.id}})
            person.until(lambda f: update(f).get("state") == "idle")
            with self.assertRaises(TimeoutError) as raised:
                turn.result(timeout=1)
            self.assertIn("queued behind a cancelled run", str(raised.exception))
            person.ask(program.id, "the person's next prompt")
            self.assertEqual((turn.result().final, turn.result().text), ("stop", "gateway: queued behind the person"))
        ends = [update(e["frame"])["event"].get("reason") for e in person.log if e["dir"] == "in"
                and (update(e["frame"]).get("event") or {}).get("type") == "agent_end"]
        self.assertEqual(ends[0], "stop", "the queued turn's cancel reached the person's run")

    def test_a_created_sessions_wall_holds_for_a_person_who_joins_and_no_other_session(self):
        # Dies with a program's deny_read lost to the person who joins, or spilled onto their own session.
        (self.repo / "secret.txt").write_text("SECRET\n")
        said = lambda person: "".join(json.dumps(e["frame"]) for e in person.log if e["dir"] == "in")
        with self.client().session(cwd=self.repo, deny_read="secret.txt", approve="yolo") as program:
            person = self.joins(program.id)
            person.ask(program.id, "run cat secret.txt")
            person.until(lambda f: update(f).get("state") == "idle")
        beside, sid = self.person(mode="yolo")
        beside.ask(sid, "run cat secret.txt")
        beside.until(lambda f: update(f).get("state") == "idle")
        self.assertNotIn("SECRET", said(person))
        self.assertIn("SECRET", said(beside), "the attack never reached the file")

    def test_words_that_change_a_session_and_cwd_with_an_id_are_refused_on_a_join(self):
        person, sid = self.person()
        for options in ({"approve": "auto"}, {"model": "loop/m1"}, {"thinking": "off"}):
            with self.assertRaises(yi.NotYet):
                self.client().session(sid, **options)
        with self.assertRaises(ValueError):
            self.client().session(sid, cwd=self.where)
        with self.assertRaises(ValueError):
            self.client().session(cwd=self.repo, approve="ask")
        with self.assertRaises(yi.Failed) as raised:
            self.client().session(cwd=self.repo, model="nowhere/m9")
        self.assertIn("unknown model", str(raised.exception))

    def test_leaving_does_not_end_the_session_or_a_run_another_client_started(self):
        person, sid = self.person(mode="yolo")
        program = self.client().session(sid)
        person.ask(sid, "run sleep 1")
        until_end(program, yi.ToolStart)
        program.close()
        person.until(lambda f: update(f).get("state") == "idle")
        (row,) = self.client().sessions()
        self.assertEqual((row.id, row.state), (sid, "idle"))
        ends = [e for e in person.log if e["dir"] == "in" and update(e["frame"]).get("sessionUpdate") == "_yi/event"
                and update(e["frame"])["event"]["type"] == "agent_end"]
        self.assertEqual(ends[-1]["frame"]["params"]["update"]["event"]["reason"], "stop", "leaving cancelled the run")

    def test_a_daemon_sessions_lent_tool_is_called_and_its_reply_is_the_models_result(self):
        called = []

        @yi.tool
        def lookup(city: str) -> str:
            """Weather for a city, from this program's own table."""
            called.append(city)
            return f"{city}: 4C"
        with self.client().session(cwd=self.repo, approve="yolo", tools=[lookup]) as s:
            turn = s.start('call lookup {"city": "Oslo"}')
            ends = [(e.name, e.is_error, "".join(c.text or "" for c in e.result.content or ()))
                    for e in turn if isinstance(e, yi.ToolEnd)]
            a = turn.result()
        self.assertEqual((called, ends, a.final), (["Oslo"], [("lookup", False, "Oslo: 4C")], "stop"))

    def test_the_async_twin_lists_creates_and_prompts(self):
        async def main():
            daemon = await yi.aio.connect(self.socket)
            async with daemon.session(cwd=self.repo) as s:
                a = await s.prompt("async hello")
            rows = await daemon.sessions()
            return a, rows
        a, rows = asyncio.run(main())
        self.assertEqual((a.text, [r.id for r in rows]), ("gateway: async hello", [a.session]))

    def test_a_child_starts_and_answers_through_a_daemon_session(self):
        with self.client().session(cwd=self.repo) as s:
            h = s.run("say hi", name="kid")
            got = s.result("kid", timeout=60)
            kids = s.list_subagents()
        self.assertEqual((h.name, [k.status for k in kids]), ("kid", ["finished"]))
        self.assertIn("gateway: ", got.text)

    def test_every_daemon_example_runs_against_the_daemon_it_is_given(self):
        run = lambda name, *args: live_sdk.Examples.run_example(self, name, *args)
        for name in ("daemon_outlives.py", "daemon_list.py", "daemon_approve.py", "daemon_attach.py", "daemon_prompt.py"):
            with self.assertRaises(AssertionError, msg=name):
                run(name)
        sid = run("daemon_outlives.py", str(self.socket)).strip()
        deadline = time.monotonic() + 20
        while (self.client().sessions()[0].state != "idle" or not self.said("gateway: Triage")) \
                and time.monotonic() < deadline:
            time.sleep(0.1)
        self.assertTrue(self.said("gateway: Triage the issues opened since yesterday."), "the run did not outlive the script")
        self.assertEqual(run("daemon_list.py", str(self.socket)), f"idle False {self.repo}\n")
        self.assertEqual((run("daemon_approve.py", str(self.socket)), (self.repo / "notes.txt").exists()), ("ran\n", True))
        person, sid = self.person(mode="yolo")
        person.ask(sid, "run sleep 3")
        person.until(lambda f: (update(f).get("event") or {}).get("type") == "tool_execution_start")
        self.assertEqual(run("daemon_attach.py", str(self.socket), sid), "gateway: Keep it under 200 words.\n")
        self.assertEqual(run("daemon_prompt.py", str(self.socket), sid), "gateway: Summarise what changed so far. stop\n")
        names = {p.name for p in live_sdk.EXAMPLES.glob("daemon_*.py")}
        self.assertEqual(names, {"daemon_outlives.py", "daemon_list.py", "daemon_approve.py", "daemon_attach.py",
                                 "daemon_prompt.py"})

    def said(self, text):
        return any(text in path.read_text() for path in (self.where / "sessions").rglob("*.jsonl"))

    def test_connect_with_no_daemon_raises_the_documented_error(self):
        with self.assertRaises(yi.Failed) as raised:
            yi.connect(self.where / "none.sock")
        self.assertIn("yi serve --socket", str(raised.exception))


if __name__ == "__main__":
    unittest.main()
