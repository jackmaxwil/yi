"""Use cases 14 and 19 against a real `yi serve` the test starts on its own socket and home, its
model a loopback endpoint (gateway.py): one session, more than one client. Run by
crates/cli/tests/python_sdk.rs, like live_sdk.py."""
import asyncio, time, unittest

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


class Attach(Served):
    """Use cases 14 and 19 against a real `yi serve`: one session, more than one client."""

    def person(self, mode="ask"):
        """A person's client, the way a console is: a raw client of the daemon, its session new."""
        person = record.Client(self.where, [], socket_path=self.socket)
        self.addCleanup(person.hang_up)
        person.call("initialize", {"protocolVersion": 2})
        sid = person.call("session/new", {"cwd": str(self.repo), "mcpServers": []})["result"]["sessionId"]
        person.call("session/set_config_option", {"sessionId": sid, "configId": "mode", "type": "id", "value": mode})
        return person, sid

    def test_two_clients_on_one_session_both_see_a_turns_events(self):
        daemon = yi.connect()
        with daemon.session(cwd=self.repo) as one, daemon.session(one.id) as two:
            mine = list(one.start("hello both"))
            theirs = until_end(two)
        self.assertEqual((texts(mine), texts(theirs)), (["gateway: hello both"], ["gateway: hello both"]))

    def test_a_session_one_client_started_is_joined_by_another_by_id_and_by_name(self):
        with yi.connect().session(cwd=self.repo) as first:
            first.prompt("the first prompt")
        (row,) = yi.connect().sessions()
        self.assertEqual((row.id, row.cwd, row.state, row.attached), (first.id, str(self.repo), "idle", False))
        with yi.connect().session(first.id) as by_id:
            a = by_id.prompt("the second prompt")
        (row,) = yi.connect().sessions()
        with yi.connect().session(row.name) as by_name:
            b = by_name.prompt("the third prompt")
        self.assertEqual((a.text, a.session, b.session), ("gateway: the second prompt", first.id, first.id))

    def test_a_prompt_returns_its_own_answer_while_another_client_is_attached(self):
        person, sid = self.person()
        with yi.connect().session(sid) as program:
            person.ask(sid, "the person's prompt")
            a = program.prompt("the program's prompt")
        self.assertEqual((a.text, a.final, a.session), ("gateway: the program's prompt", "stop", sid))

    def test_an_ask_is_left_without_approve_and_answered_once_with_it(self):
        person, sid = self.person()
        with yi.connect().session(sid) as watcher:
            person.ask(sid, "run touch left")
            until_end(watcher, yi.AgentEvent.PermissionRequested)
            (pending,) = watcher.pending()
            time.sleep(0.5)
            self.assertEqual(watcher.pending(), (pending,), "the ask was answered while the program watched")
            self.assertEqual((pending.tool, pending.args), ("bash", {"command": "touch left"}))
            self.assertFalse((self.repo / "left").exists(), "an attached program answered without approve=")
            record.answered(person, "reject_once")
            until_end(watcher)
        calls = []
        with yi.connect().session(sid, approve=lambda call: calls.append(call) or yi.ALLOW) as approver:
            person.ask(sid, "run touch made")
            until_end(approver)
            self.assertEqual(approver.pending(), ())
        self.assertEqual([(c.tool, c.args) for c in calls], [("bash", {"command": "touch made"})])
        self.assertTrue((self.repo / "made").exists())

    def test_mode_and_model_words_set_the_shared_session_and_a_refused_one_names_the_daemons_refusal(self):
        with yi.connect().session(cwd=self.repo, approve="ask", model="loop/m1", thinking="off") as s:
            s.start("run touch asked")
            until_end(s, yi.AgentEvent.PermissionRequested)
            (pending,) = s.pending()
        self.assertEqual(pending.args, {"command": "touch asked"})
        with self.assertRaises(yi.Failed) as raised:
            yi.connect().session(cwd=self.repo, model="nowhere/m9")
        self.assertIn("unknown model", str(raised.exception))

    def test_leaving_does_not_end_the_session_or_a_run_another_client_started(self):
        person, sid = self.person(mode="yolo")
        program = yi.connect().session(sid)
        person.ask(sid, "run sleep 1")
        until_end(program, yi.ToolStart)
        program.close()
        update = lambda f: (f.get("params") or {}).get("update") or {}
        person.until(lambda f: update(f).get("state") == "idle")
        (row,) = yi.connect().sessions()
        self.assertEqual((row.id, row.state), (sid, "idle"))
        with yi.connect().session(sid) as again:
            self.assertEqual(again.prompt("still there").text, "gateway: still there")
        ends = [e for e in person.log if e["dir"] == "in" and update(e["frame"]).get("sessionUpdate") == "_yi/event"
                and update(e["frame"])["event"]["type"] == "agent_end"]
        self.assertEqual(ends[-1]["frame"]["params"]["update"]["event"]["reason"], "stop", "leaving cancelled the run")

    def test_the_async_twin_lists_joins_and_prompts(self):
        async def main():
            daemon = await yi.aio.connect(self.socket)
            async with daemon.session(cwd=self.repo) as s:
                a = await s.prompt("async hello")
            rows = await daemon.sessions()
            return a, rows
        a, rows = asyncio.run(main())
        self.assertEqual((a.text, [r.id for r in rows]), ("gateway: async hello", [a.session]))

    def test_every_daemon_example_runs_against_the_daemon(self):
        run = lambda name, *args: live_sdk.Examples.run_example(self, name, *args)
        sid = run("daemon_outlives.py").strip()
        deadline = time.monotonic() + 20
        while (yi.connect().sessions()[0].state != "idle" or not self.said("gateway: Triage")) \
                and time.monotonic() < deadline:
            time.sleep(0.1)
        self.assertTrue(self.said("gateway: Triage the issues opened since yesterday."), "the run did not outlive the script")
        self.assertEqual(run("daemon_list.py"), f"idle False {self.repo}\n")
        person, sid = self.person(mode="ask")
        self.assertEqual((run("daemon_approve.py", sid), (self.repo / "notes.txt").exists()), ("ran\n", True))
        person, sid = self.person(mode="yolo")
        person.ask(sid, "run sleep 3")
        update = lambda f: (f.get("params") or {}).get("update") or {}
        person.until(lambda f: (update(f).get("event") or {}).get("type") == "tool_execution_start")
        self.assertEqual(run("daemon_attach.py", sid), "gateway: Keep it under 200 words.\n")
        names = {p.name for p in live_sdk.EXAMPLES.glob("daemon_*.py")}
        self.assertEqual(names, {"daemon_outlives.py", "daemon_list.py", "daemon_approve.py", "daemon_attach.py"})

    def said(self, text):
        return any(text in path.read_text() for path in (self.where / "sessions").rglob("*.jsonl"))

    def test_connect_with_no_daemon_raises_the_documented_error(self):
        with self.assertRaises(yi.Failed) as raised:
            yi.connect(self.where / "none.sock")
        self.assertIn("yi serve --socket", str(raised.exception))


if __name__ == "__main__":
    unittest.main()
