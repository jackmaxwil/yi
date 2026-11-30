"""Frame routing over streams the real `yi acp` wrote (fixtures/, recorded by record.py before the
parser existed): each fixture is replayed to the protocol core, which must send the requests the
recorder sent, in order, and end each turn with the Answer the stream implies."""
import json, pathlib, unittest

import yi_sdk
from yi_sdk import _core, _wire

FIXTURES = pathlib.Path(__file__).parent / "fixtures"


def frames(name):
    return [json.loads(line) for line in (FIXTURES / f"{name}.jsonl").read_text().splitlines()]


def updates(name):
    return [e["frame"]["params"]["update"] for e in frames(name)
            if e["dir"] == "in" and "update" in (e["frame"].get("params") or {})]


class Replay:
    """Serves the recorded incoming frames; maps each recorded request id onto the id the core
    chose for the same request, and refuses a request the recorder did not make next."""

    def __init__(self, name):
        log = frames(name)
        self.incoming = [e["frame"] for e in log if e["dir"] == "in"]
        self.requests = [e["frame"] for e in log if e["dir"] == "out" and "method" in e["frame"]]
        self.ids, self.sent = {}, []

    def run(self, gen):
        value = None
        while True:
            try:
                effect = gen.send(value)
            except StopIteration as stop:
                return stop.value
            value = self.do(effect)

    def do(self, effect):
        if effect[0] == "call":
            try:
                return True, effect[1](effect[2])
            except Exception as error:
                return False, error
        if effect[0] == "send":
            frame = json.loads(effect[1])
            self.sent.append(frame)
            if "method" in frame:
                expected = self.requests.pop(0)
                assert frame["method"] == expected["method"], (frame["method"], expected["method"])
                if "id" in frame:
                    self.ids[expected["id"]] = frame["id"]
            return True
        if not self.incoming:
            return None
        frame = self.incoming.pop(0)
        if not isinstance(frame, dict):
            return frame
        frame = dict(frame)
        if "method" not in frame and frame.get("id") in self.ids:
            frame["id"] = self.ids[frame["id"]]
        return frame

    def answers(self):
        return [f["result"]["outcome"]["optionId"] for f in self.sent if "method" not in f]


def replay(name, prompts, cwd=None, last=False, **options):
    pipe, core = Replay(name), _core.Core({"cwd": cwd or f"/scratch/{name}/repo", **options})
    pipe.run(core.open(last=last))
    answers = []
    for text in prompts:
        turn = pipe.run(core.start(text))
        answers.append(pipe.run(core.finish(turn)))
    pipe.run(core.close())
    return pipe, core, answers


class FrameRouting(unittest.TestCase):
    def test_a_plain_turn_ends_at_its_idle_with_the_reply_text(self):
        _, core, (a,) = replay("plain_turn", ["What does this repository do?"])
        self.assertEqual((a.text, a.final, a.session, a.cost), ("faux: ", "stop", core.sid, 0.0))
        self.assertTrue(a)
        self.assertEqual(a.usage.total_tokens, 0)

    def test_two_turns_on_one_session_answer_one_each(self):
        _, _, (first, second) = replay("two_turns", ["Read the auth module.", "Now add rate limiting."])
        self.assertEqual((first.text, second.text), ("First, the auth module.", "Then rate limiting."))
        self.assertEqual(first.session, second.session)

    def test_a_second_process_finds_the_newest_session_here_and_resumes_it(self):
        log = frames("resumed")
        cut = next(i for i, e in enumerate(log) if e["dir"] == "note" and e["frame"].startswith("a second"))
        stored = next(e["frame"]["result"]["sessionId"] for e in log
                      if e["dir"] == "in" and "sessionId" in (e["frame"].get("result") or {}))
        pipe = Replay("resumed")
        pipe.incoming = [e["frame"] for e in log[cut:] if e["dir"] == "in"]
        pipe.requests = [e["frame"] for e in log[cut:] if e["dir"] == "out" and "method" in e["frame"]]
        core = _core.Core({"cwd": "/scratch/resumed/repo"})
        self.assertEqual(pipe.run(core.open(last=True)), stored)
        a = pipe.run(core.finish(pipe.run(core.start("Go ahead with step 1."))))
        self.assertEqual((a.text, a.session), ("Step one done.", stored))

    def test_with_no_callback_a_permission_ask_is_refused_and_recorded(self):
        pipe, _, (a,) = replay("permission_denied", ["Tidy the note."], approve="ask")
        self.assertEqual(pipe.answers(), ["reject_once"])
        self.assertEqual(a.final, "denied")
        self.assertFalse(a)
        (denied,) = a.denied
        self.assertEqual((denied.call.tool, denied.call.args["path"], denied.call.id), ("write", "note.txt", "c1"))
        self.assertIn("Always allow this exact call", denied.call.rules)

    def test_a_callback_that_allows_answers_allow_once(self):
        seen = []
        pipe, _, (a,) = replay("permission_allowed", ["Tidy the note."],
                               approve=lambda call: seen.append(call) or yi_sdk.ALLOW)
        self.assertEqual(pipe.answers(), ["allow_once"])
        self.assertEqual((seen[0].tool, a.final, a.text, a.denied), ("write", "stop", "wrote the note", ()))

    def test_a_question_is_answered_by_on_ask_as_the_next_prompt(self):
        asked = []
        pipe, core = Replay("ask_user"), _core.Core({"cwd": "/scratch/ask_user/repo",
                                                     "on_ask": lambda q: asked.append(q) or "postgres"})
        pipe.run(core.open())
        a = pipe.run(core.finish(pipe.run(core.start("Upgrade the database driver."))))
        pipe.run(core.close())
        self.assertEqual((asked[0].question, tuple(o.label for o in asked[0].options)), ("Which driver?", ("postgres", "sqlite")))
        self.assertEqual(pipe.sent[-2]["params"]["prompt"][0]["text"], "postgres")
        self.assertEqual((a.final, a.text, a.asked), ("stop", "Using postgres.", ()))

    def test_with_no_on_ask_a_question_ends_the_turn_asked(self):
        turn = _core.TurnState({}, "s")
        turn.replied({"messageId": "msg_p1"})
        for update in updates("ask_user"):
            if not turn.done:
                turn.feed(update)
        a = turn.end()
        self.assertEqual((a.final, a.asked[0].question), ("asked", "Which driver?"))

    def test_events_are_typed_and_text_deltas_are_the_reply(self):
        turn = _core.TurnState({}, "s")
        turn.replied({"messageId": "msg_p1"})
        for update in updates("permission_allowed"):
            turn.feed(update)
        kinds = [type(item) for item in turn.items]
        self.assertIn(yi_sdk.ToolStart, kinds)
        self.assertIn(yi_sdk.ToolEnd, kinds)
        self.assertIn(_wire.AgentEvent.PermissionResolved, kinds)
        self.assertEqual("".join(i.delta for i in turn.items if isinstance(i, yi_sdk.Text)), "wrote the note")
        start = next(i for i in turn.items if isinstance(i, yi_sdk.ToolStart))
        self.assertEqual((start.name, start.args), ("write", {"path": "note.txt", "content": "tidy\n"}))

    def test_an_unknown_event_type_reaches_the_reader_as_other(self):
        raw = {"type": "brand_new_event", "payload": 1}
        self.assertEqual(_core.event(raw), _wire.AgentEvent.Other(raw))
        nested = {"type": "message_update", "assistantMessageEvent": {"type": "laser"}}
        self.assertIsInstance(_core.event(nested).assistant_message_event, _wire.AssistantMessageEvent.Other)
        self.assertEqual(_core.event("not an object"), _wire.AgentEvent.Other("not an object"))



def ended(name, prompts, **options):
    return replay(name, prompts, **options)[2]


class Attribution(unittest.TestCase):
    """A permission ask is judged only by what the request itself names."""

    def test_a_childs_ask_is_refused_without_asking_the_callback(self):
        seen = []
        pipe, _, (a,) = replay("child", ["Delegate the tidy."], approve=lambda call: seen.append(call) or yi_sdk.ALLOW)
        self.assertEqual([c.tool for c in seen], ["ipython"])
        self.assertEqual(pipe.answers(), ["allow_once", "reject_once"])
        (denied,) = a.denied
        self.assertEqual((denied.call.child, denied.call.tool, denied.call.id), ("kid", "", "k1"))
        self.assertIn("+k", denied.call.patch)

    def test_a_childs_ask_is_refused_even_when_its_call_id_matches_a_root_call(self):
        seen, pipe = [], Replay("child")
        for frame in pipe.incoming:
            subject = (frame.get("params") or {}).get("subject")
            if frame.get("method") == "session/request_permission" and subject:
                subject["toolCall"]["toolCallId"] = "root1"
        core = _core.Core({"cwd": "/scratch/child/repo", "approve": lambda call: seen.append(call) or True})
        pipe.run(core.open())
        a = pipe.run(core.finish(pipe.run(core.start("Delegate the tidy."))))
        self.assertEqual([c.tool for c in seen], ["ipython"])
        self.assertEqual((pipe.answers(), a.denied[0].call.child), (["allow_once", "reject_once"], "kid"))

    def test_a_root_ask_with_no_subject_is_tied_to_its_call_by_the_permission_event(self):
        seen = []
        pipe, _, (a,) = replay("bash_ask", ["Say hi."], approve=lambda call: seen.append(call) or True)
        self.assertEqual([(c.tool, c.args, c.id) for c in seen], [("bash", {"command": "echo hi"}, "b1")])
        self.assertEqual((pipe.answers(), a.final), (["allow_once"], "stop"))

    def test_an_ask_no_call_of_this_turn_names_is_refused_without_the_callback(self):
        turn = _core.TurnState({}, "s")
        call, why = turn.call_of({"title": "bash requires permission", "description": "rm -rf ~"})
        self.assertIsNotNone(why)
        self.assertEqual(call.tool, "")


class Endings(unittest.TestCase):
    def test_a_run_the_loop_guard_stopped_is_not_a_clean_stop(self):
        first, second = ended("guard", ["Finish.", "Check again."])
        self.assertEqual((first.final, second.final, bool(second)), ("stop", "guard", False))

    def test_every_run_end_but_stop_is_its_own_final(self):
        for reason, final in (("error", "error"), ("length", "length"), ("drained", "drained"),
                              ("aborted", "cancelled"), ("brand_new", "error"), ("stop", "stop")):
            turn = _core.TurnState({}, "s")
            turn.replied({"messageId": "msg_p1"})
            for update in updates("guard")[:-1]:
                if update.get("sessionUpdate") == "_yi/event" and update["event"]["type"] == "agent_end":
                    update = {**update, "event": {**update["event"], "reason": reason}}
                if not turn.done:
                    turn.feed(update)
            self.assertEqual(turn.end().final, final, reason)

    def test_usage_and_cost_are_summed_and_an_unreported_usage_has_no_cost(self):
        counted, unknown = ended("usage", ["Read the readme.", "Again."])
        self.assertEqual((counted.usage.input, counted.usage.total_tokens), (30, 60))
        self.assertAlmostEqual(counted.cost, 0.6)
        self.assertEqual((unknown.cost, unknown.usage.unknown), (None, True))

    def test_a_childs_spend_is_its_latest_total_counted_once(self):
        (a,) = ended("child", ["Delegate the tidy."], approve=lambda call: True)
        totals = [u["event"]["update"] for u in updates("child")
                  if u.get("sessionUpdate") == "_yi/event" and u["event"]["type"] == "child_update"]
        child_cost, child_tokens = totals[-1].get("cost"), totals[-1]["tokenCount"]
        self.assertGreater(child_cost, 0)
        self.assertAlmostEqual(a.cost, 0.06 + 0.22 + child_cost)
        self.assertEqual(a.usage.total_tokens, 6 + 22 + child_tokens)

    def test_a_prompt_during_a_run_the_session_started_itself_gets_its_own_answer(self):
        pipe, core = Replay("self_started"), _core.Core({"cwd": "/scratch/self_started/repo"})
        pipe.run(core.open())
        started = pipe.run(core.finish(pipe.run(core.start("Start the slow job."))))
        turn, deltas = pipe.run(core.start("next")), []
        while (item := pipe.run(core.next(turn))) is not None:
            deltas += [item.delta] if isinstance(item, yi_sdk.Text) else []
        self.assertEqual((started.text, turn.answer.text, turn.answer.final), ("started it", "answer to next", "stop"))
        self.assertEqual(deltas, ["answer to next"], "the run the session started itself leaked into the turn")

    def test_an_event_gap_and_a_line_that_is_not_an_object_do_not_stop_a_turn(self):
        pipe, core = Replay("plain_turn"), _core.Core({"cwd": "/scratch/plain_turn/repo"})
        pipe.run(core.open())
        pipe.incoming[:0] = [["not", "an", "object"], {"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": core.sid, "update": {"sessionUpdate": "_yi/event_gap", "dropped": 3}}}]
        a = pipe.run(core.finish(pipe.run(core.start("What does this repository do?"))))
        self.assertEqual((a.text, a.final), ("faux: ", "stop"))


class Verbs(unittest.TestCase):
    def test_steer_and_cancel_on_an_ended_turn_raise_and_send_nothing(self):
        pipe, core = Replay("plain_turn"), _core.Core({"cwd": "/scratch/plain_turn/repo"})
        pipe.run(core.open())
        turn = pipe.run(core.start("What does this repository do?"))
        pipe.run(core.finish(turn))
        sent = len(pipe.sent)
        for verb in (lambda: core.steer("late", turn), lambda: core.cancel(turn)):
            with self.assertRaises(yi_sdk.Failed):
                pipe.run(verb())
        self.assertEqual(len(pipe.sent), sent)

    def test_a_raising_callback_refuses_records_and_re_raises(self):
        pipe, core = Replay("permission_denied"), _core.Core({"cwd": "/scratch/permission_denied/repo",
                                                              "approve": lambda call: 1 / 0})
        pipe.run(core.open())
        turn = pipe.run(core.start("Tidy the note."))
        with self.assertRaises(ZeroDivisionError):
            pipe.run(core.finish(turn))
        self.assertEqual(pipe.answers(), ["reject_once"])
        self.assertEqual(turn.denied[0].reason, "the approve callback raised ZeroDivisionError")

    def test_a_name_is_not_an_id_and_another_protocol_is_refused(self):
        with self.assertRaises(yi_sdk.NotYet):
            Replay("plain_turn").run(_core.Core({}).open("release-notes"))
        pipe = Replay("plain_turn")
        pipe.incoming[0] = {**pipe.incoming[0], "result": {**pipe.incoming[0]["result"], "protocolVersion": 3}}
        with self.assertRaises(yi_sdk.Failed) as raised:
            pipe.run(_core.Core({}).open())
        self.assertIn("protocol version 3", str(raised.exception))

    def test_the_binarys_version_is_kept(self):
        pipe, core = Replay("plain_turn"), _core.Core({"cwd": "/scratch/plain_turn/repo"})
        pipe.run(core.open())
        self.assertEqual(core.info["version"], frames("plain_turn")[2]["frame"]["result"]["info"]["version"])


if __name__ == "__main__":
    unittest.main()
