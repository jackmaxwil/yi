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

    def __init__(self, name, skip=()):
        log = frames(name)
        self.incoming = [e["frame"] for e in log if e["dir"] == "in"]
        self.requests = [e["frame"] for e in log if e["dir"] == "out" and "method" in e["frame"]
                         and e["frame"]["method"] not in skip]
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
        tag = ((frame.get("params") or {}).get("_meta") or {}).get("yi", {}).get("replayTo")
        if tag in self.ids:
            # The daemon tags a replay with the id its client sent, so the recorded id maps as a reply's does.
            frame["params"] = {**frame["params"], "_meta": {"yi": {"replayTo": self.ids[tag]}}}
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

    def test_a_childs_ask_reaches_the_callback_naming_the_child_and_its_tool(self):
        seen = []
        pipe, _, (a,) = replay("child", ["Delegate the tidy."], approve=lambda call: seen.append(call) or yi_sdk.ALLOW)
        self.assertEqual([(c.tool, c.child) for c in seen], [("ipython", None), ("write", "kid")])
        self.assertEqual(pipe.answers(), ["allow_once", "allow_once"])
        self.assertEqual((seen[1].id, seen[1].args, a.denied), ("k1", {}, ()))
        self.assertIn("+k", seen[1].patch)

    def test_a_childs_ask_the_callback_refuses_is_listed_with_its_child(self):
        seen, pipe = [], Replay("child")
        for frame in pipe.incoming:
            subject = (frame.get("params") or {}).get("subject")
            if frame.get("method") == "session/request_permission" and subject:
                subject["toolCall"]["toolCallId"] = "root1"
        core = _core.Core({"cwd": "/scratch/child/repo", "approve": lambda call: seen.append(call) or not call.child})
        pipe.run(core.open())
        a = pipe.run(core.finish(pipe.run(core.start("Delegate the tidy."))))
        self.assertEqual([c.tool for c in seen], ["ipython", "write"])
        self.assertEqual((pipe.answers(), a.denied[0].call.child), (["allow_once", "reject_once"], "kid"))
        self.assertEqual(a.denied[0].call.args, {}, "a child's root-matching call id must not borrow root args")

    def test_an_ask_that_beats_its_prompts_reply_and_first_update_is_still_judged(self):
        # Yi writes the prompt's reply after submitting the run, so under load the run's ask comes first.
        seen, pipe = [], Replay("permission_allowed")
        ask = next(f for f in pipe.incoming if f.get("method") == "session/request_permission")
        pipe.incoming.remove(ask)
        pipe.incoming.insert(next(i for i, f in enumerate(pipe.incoming)
                                  if (f.get("params") or {}).get("update", {}).get("sessionUpdate") == "user_message"), ask)
        core = _core.Core({"cwd": "/scratch/permission_allowed/repo", "approve": lambda call: seen.append(call) or True})
        pipe.run(core.open())
        a = pipe.run(core.finish(pipe.run(core.start("Tidy the note."))))
        self.assertEqual(([(c.tool, c.args["path"]) for c in seen], pipe.answers(), a.final),
                         ([("write", "note.txt")], ["allow_once"], "stop"))

    def test_a_childs_ask_titled_as_a_roots_waiting_one_leaves_the_root_its_call(self):
        turn, title = _core.TurnState({}, "s"), "write requires permission"
        turn.requested, turn.calls = [("r1", title)], {"r1": ("write", {"path": "root.txt"})}
        kid, _ = turn.call_of({"title": title, "_meta": {"yi": {"asker": {"childId": "kid"}}}})
        root, why = turn.call_of({"title": title})
        self.assertEqual((kid.id, kid.args, root.id, root.args, why), ("", {}, "r1", {"path": "root.txt"}, None))

    def test_a_childs_ask_whose_title_names_no_tool_has_none_and_no_answer_refuses(self):
        seen, pipe = [], Replay("child")
        for frame in pipe.incoming:
            if frame.get("method") == "session/request_permission" and (frame.get("params") or {}).get("_meta"):
                frame["params"]["title"] = "git push"
        core = _core.Core({"cwd": "/scratch/child/repo", "approve": lambda call: seen.append(call) or (None if call.child else True)})
        pipe.run(core.open())
        a = pipe.run(core.finish(pipe.run(core.start("Delegate the tidy."))))
        self.assertEqual([(c.tool, c.child) for c in seen], [("ipython", None), (None, "kid")])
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

    def test_a_shared_name_lists_its_sessions_to_a_cut_and_an_upper_case_id_is_an_id(self):
        rows = [{"sessionId": f"01a00000-0000-7000-8000-{n:012d}", "title": "notes", "cwd": "/r"} for n in range(11)]
        sent = []

        def drive(gen):
            value, pending = None, []
            while True:
                try:
                    effect = gen.send(value)
                except StopIteration as stop:
                    return stop.value
                value = None
                if effect[0] == "send":
                    frame = json.loads(effect[1])
                    sent.append(frame)
                    result = {"initialize": {"protocolVersion": 2}, "session/list": {"sessions": rows},
                              "session/resume": {}}.get(frame.get("method"), {})
                    pending.append({"jsonrpc": "2.0", "id": frame["id"], "result": result})
                    value = True
                elif effect[0] == "read":
                    value = pending.pop(0) if pending else None

        with self.assertRaises(yi_sdk.Failed) as shared:
            drive(_core.Core({"cwd": "/r"}).open("notes"))
        said = str(shared.exception)
        self.assertEqual((said.count("'notes'"), "[… 8 of 11 sessions shown (NAMES_SHOWN, 8)" in said), (9, True), said)
        upper = "01A00000-0000-7000-8000-00000000000A"
        self.assertEqual(drive(_core.Core({"cwd": "/r"}).open(upper)), upper.lower())
        self.assertNotIn("session/list", [frame.get("method") for frame in sent[-2:]])

    def test_another_protocol_is_refused(self):
        pipe = Replay("plain_turn")
        pipe.incoming[0] = {**pipe.incoming[0], "result": {**pipe.incoming[0]["result"], "protocolVersion": 3}}
        with self.assertRaises(yi_sdk.Failed) as raised:
            pipe.run(_core.Core({}).open())
        self.assertIn("protocol version 3", str(raised.exception))

    def test_the_binarys_version_is_kept(self):
        pipe, core = Replay("plain_turn"), _core.Core({"cwd": "/scratch/plain_turn/repo"})
        pipe.run(core.open())
        self.assertEqual(core.info["version"], frames("plain_turn")[2]["frame"]["result"]["info"]["version"])


def joined(name, **options):
    """A program's client of the recorded daemon, joined to the person's session as recorded."""
    pipe, core = Replay(name), _core.Core(options, attached=True)
    sid = next(f["params"]["sessionId"] for f in pipe.requests if f["method"] == "session/resume")
    pipe.run(core.hello())
    if pipe.requests[0]["method"] == "session/list":
        core.listed = pipe.run(core.listing())
    pipe.run(core.join(sid))
    return pipe, core


def created(name, mode, **options):
    """A program's client that created the recorded session, which a person then joined. The
    recording set `mode`, as a core given `approve=` does (a function sets ask)."""
    pipe = Replay(name, skip=() if "approve" in options else ("session/set_config_option",))
    core = _core.Core(options, attached=True)
    pipe.run(core.hello())
    pipe.run(core.join(None))
    return pipe, core


def until_asked(pipe, core):
    core.tailing = True
    while not isinstance(pipe.run(core.tail()), _wire.AgentEvent.PermissionRequested):
        pass


def drain(pipe, core):
    core.tailing, seen = True, []
    try:
        while (item := pipe.run(core.tail())) is not None:
            seen.append(item)
    except yi_sdk.Failed:
        pass
    return seen


class Joined(unittest.TestCase):
    """A program joined to a person's session: it watches and nudges, and answers nothing."""

    def test_the_daemons_list_reads_as_session_records(self):
        _, core = joined("attach_ask")
        (row,) = core.listed
        self.assertEqual((row.id, row.attached, row.unseen, row.pinned), (core.sid, True, 0, False))
        self.assertTrue(row.cwd.endswith("/attach_ask/repo"))

    def test_the_persons_ask_is_left_and_listed_pending_for_this_session(self):
        pipe, core = joined("attach_ask")
        until_asked(pipe, core)
        (pending,) = pipe.run(core.pending())
        asked = [f for f in pipe.sent if f.get("method") == "_yi/pending"]
        self.assertEqual(pipe.answers(), [], "a joined program answered the person's ask")
        self.assertEqual([f["params"] for f in asked], [{"sessionId": core.sid}])
        self.assertEqual((pending.tool, pending.args, pending.title),
                         ("bash", {"command": "touch made"}, "bash requires permission"))

    def test_events_start_from_now_and_replay_nothing_earlier(self):
        pipe, core = joined("attach_ask")
        pipe.run(core.pending())
        kinds = {type(e) for e in drain(pipe, core)}
        self.assertNotIn(_wire.AgentEvent.AgentStart, kinds, "events() replayed a run's start it read before")
        self.assertNotIn(_wire.AgentEvent.PermissionRequested, kinds)
        self.assertIn(_wire.AgentEvent.AgentEnd, kinds)

    def test_an_ask_held_from_before_joining_is_left(self):
        pipe, core = joined("attach_held")
        (pending,) = pipe.run(core.pending())
        self.assertEqual(pipe.answers(), [])
        self.assertEqual(pending.description, "tool invocation is not read-only: touch held")

    def test_a_request_for_the_person_is_left_unanswered(self):
        pipe, core = joined("attach_ask")
        pipe.incoming.insert(0, {"jsonrpc": "2.0", "id": "show_s_0", "method": "_yi/show", "params": {"sessionId": core.sid}})
        drain(pipe, core)
        self.assertEqual([f for f in pipe.sent if "method" not in f], [], "a program answered the person's request")

    def test_a_joined_session_takes_no_word_that_changes_it_and_sends_nothing(self):
        sid = "01a22c77-1fb2-7db3-a378-fde3760811a5"
        for options, door in (({"approve": "auto"}, "person's session"),
                              ({"model": "loop/m1"}, "person's session"), ({"thinking": "off"}, "person's session")):
            pipe = Replay("attach_held")
            with self.assertRaises(yi_sdk.NotYet) as raised:
                pipe.run(_core.Core(options, attached=True).open(sid))
            self.assertIn(door, str(raised.exception))
            self.assertEqual(pipe.sent, [])
        with self.assertRaises(ValueError):
            Replay("attach_held").run(_core.Core({"cwd": "/elsewhere"}, attached=True).open(sid))

    def test_leaving_sends_nothing_so_the_session_and_its_run_go_on(self):
        pipe, core = created("attach_created_turn", "ask")
        pipe.run(core.start("the program's prompt"))
        sent = len(pipe.sent)
        pipe.run(core.close())
        self.assertEqual(pipe.sent[sent:], [], "leaving a session cancelled or closed it")


class Created(unittest.TestCase):
    """A session the program created, which a person joined: its own runs are its own."""

    def test_a_prompt_beside_the_persons_run_gets_its_own_answer_and_events_see_both(self):
        pipe, core = created("attach_created_turn", "ask")
        core.tailing = True
        a = pipe.run(core.finish(pipe.run(core.start("the program's prompt"))))
        self.assertEqual((a.text, a.final), ("gateway: the program's prompt", "stop"))
        texts = [e.delta for e in drain(pipe, core) if isinstance(e, yi_sdk.Text)]
        self.assertEqual(texts, ["gateway: the person's prompt", "gateway: the program's prompt"])

    def test_a_function_answers_its_own_runs_ask_once_and_never_the_persons(self):
        seen = []
        pipe, core = created("attach_own_ask", "ask", approve=lambda call: seen.append(call) or yi_sdk.ALLOW)
        a = pipe.run(core.finish(pipe.run(core.start("run touch mine"))))
        drain(pipe, core)
        self.assertEqual([(c.tool, c.args) for c in seen], [("bash", {"command": "touch mine"})])
        self.assertEqual(pipe.answers(), ["allow_once"], "the program answered the person's ask")
        self.assertEqual((a.final, a.text, a.denied), ("stop", "ran", ()))

    def test_an_ask_that_lands_before_its_permission_event_is_still_judged(self):
        seen = []
        pipe, core = created("attach_own_ask", "ask", approve=lambda call: seen.append(call) or yi_sdk.ALLOW)
        ask = next(i for i, f in enumerate(pipe.incoming) if f.get("method") == "session/request_permission")
        event = max(i for i, f in enumerate(pipe.incoming[:ask])
                    if (update := (f.get("params") or {}).get("update") or {}).get("event", {}).get("type") == "permission_requested")
        pipe.incoming.insert(ask, pipe.incoming.pop(event))
        a = pipe.run(core.finish(pipe.run(core.start("run touch mine"))))
        self.assertEqual(([c.args for c in seen], pipe.answers(), a.final), ([{"command": "touch mine"}], ["allow_once"], "stop"))

    def test_a_function_returning_none_or_raising_sends_nothing(self):
        pipe, core = created("attach_own_ask", "ask", approve=lambda call: None)
        a = pipe.run(core.finish(pipe.run(core.start("run touch mine"))))
        self.assertEqual((pipe.answers(), a.denied), ([], ()))
        pipe, core = created("attach_own_ask", "ask", approve=lambda call: 1 / 0)
        turn = pipe.run(core.start("run touch mine"))
        with self.assertRaises(ZeroDivisionError):
            pipe.run(core.finish(turn))
        self.assertEqual(pipe.answers(), [])

    def test_with_no_function_its_own_runs_ask_is_refused_and_listed(self):
        pipe, core = created("attach_own_ask", "ask")
        a = pipe.run(core.finish(pipe.run(core.start("run touch mine"))))
        drain(pipe, core)
        self.assertEqual(pipe.answers(), ["reject_once"])
        self.assertEqual((a.final, [d.call.args for d in a.denied]), ("denied", [{"command": "touch mine"}]))

    def test_another_clients_prompt_inside_the_run_ends_the_turn_shared(self):
        pipe, core = created("attach_shared", "yolo", approve="yolo")
        a = pipe.run(core.finish(pipe.run(core.start("run sleep 2"))))
        self.assertEqual((a.final, a.text), ("shared", "ran"), "another prompt's reply was taken as this turn's")

    def test_a_prompt_dropped_when_the_run_ahead_is_cancelled_ends_dropped(self):
        pipe, core = created("attach_dropped", "yolo", approve="yolo")
        a = pipe.run(core.finish(pipe.run(core.start("the program's queued prompt"))))
        self.assertEqual((a.final, bool(a)), ("dropped", False))

    def test_a_record_after_an_event_gap_says_how_many_events_were_lost(self):
        turns = pathlib.Path(__file__).resolve().parents[3] / "crates/types/tests/fixtures/acp/turn"
        for name, lost, value in (("idle-gap-v1", 7, {"n": 1}), ("idle-v1", None, None)):
            update = json.loads((turns / f"{name}.jsonl").read_text().splitlines()[0])["params"]["update"]
            msg = update["_meta"]["yi"]["turn"]["messageIds"][0]
            turn = _core.TurnState({}, "s", schema=dict)
            turn.replied({"messageId": msg})
            turn.feed({"sessionUpdate": "user_message", "messageId": msg})
            turn.feed(update)
            a = turn.end()
            self.assertEqual((a.events_dropped, a.value, a.usage.total_tokens), (lost, value, 10020), name)

    def test_a_prompt_the_daemon_says_it_dropped_ends_dropped(self):
        turn = _core.TurnState({}, "s")
        turn.replied({"messageId": "msg_p9", "queuePlace": 1})
        turn.feed({"sessionUpdate": "_yi/prompt_dropped", "messageId": "msg_p9", "reason": "the session closed"})
        self.assertEqual(turn.end().final, "dropped")

    def test_a_queued_turns_steer_and_cancel_refuse_and_never_reach_the_run_ahead(self):
        pipe, core = created("attach_dropped", "yolo", approve="yolo")
        turn = pipe.run(core.start("the program's queued prompt"))
        sent = len(pipe.sent)
        for verb in (lambda: core.cancel(turn), lambda: core.steer("x", turn)):
            with self.assertRaises(yi_sdk.Failed) as raised:
                pipe.run(verb())
            self.assertIn("queued behind another run", str(raised.exception))
        self.assertEqual(pipe.sent[sent:], [])

    def test_a_closed_connection_names_the_daemon(self):
        pipe, core = created("attach_created_turn", "ask")
        pipe.incoming = pipe.incoming[:1]
        with self.assertRaises(yi_sdk.Failed) as raised:
            pipe.run(core.finish(pipe.run(core.start("the program's prompt"))))
        self.assertIn("the daemon closed this connection", str(raised.exception))

    def test_ask_mode_with_no_function_and_a_missing_door_raise_at_the_call(self):
        with self.assertRaises(ValueError):
            _core.Core({"approve": "ask"}, attached=True)
        for options, door in (({"session_dir": "/s"}, "where the daemon does"), ({"unattended": True}, "--headless"),
                              ({"model": yi_sdk.testing.faux(["x"])}, "--faux")):
            with self.assertRaises(yi_sdk.NotYet) as raised:
                _core.Core(options, attached=True)
            self.assertIn(door, str(raised.exception))

    def test_connect_with_no_daemon_says_how_to_start_one(self):
        path = str(FIXTURES / "no-daemon.sock")
        with self.assertRaises(yi_sdk.Failed) as raised:
            yi_sdk.connect(path)
        self.assertIn(f"`yi serve --socket {path}`", str(raised.exception))



class DaemonWords(unittest.TestCase):
    """A daemon session's launch words and its cursor, over a recorded `yi serve`."""

    WORDS = {"cwd": "/scratch/attach_since/repo", "scope": "notes/**", "deny_read": "secret.txt"}

    def opened(self, pipe):
        core = _core.Core(dict(self.WORDS), attached=True)
        pipe.run(core.hello())
        pipe.run(core.join(None))
        for text in ("say one", "say two"):
            pipe.run(core.finish(pipe.run(core.start(text))))
        return core

    def cursor(self):
        sent = [e["frame"] for e in frames("attach_since") if e["dir"] == "out"]
        return next(f for f in sent if f.get("method") == "session/resume")["params"]["_meta"]["yi"]["replayAfter"]

    def test_the_words_ride_session_new_and_a_cursor_replays_to_this_client(self):
        # Dies with a word left off `session/new`, or a daemon session's catch-up refused or misread.
        pipe = Replay("attach_since")
        core = self.opened(pipe)
        new = next(f for f in pipe.sent if f.get("method") == "session/new")
        self.assertEqual(new["params"]["_meta"]["yi"]["launch"], {"scope": ["notes/**"], "denyRead": ["secret.txt"]})
        feed = pipe.run(core.entries(self.cursor()))
        self.assertTrue(feed.mine)
        self.assertIn("two", " ".join(said(stored) for stored in feed.out))
        self.assertNotIn("one", " ".join(said(stored) for stored in feed.out))

    def test_a_replay_tagged_for_another_client_is_not_this_feeds(self):
        # Dies with a replay the daemon fanned out read as this client's own: an old daemon routes none.
        pipe = Replay("attach_since")
        core = self.opened(pipe)
        for frame in pipe.incoming:
            if ((frame.get("params") or {}).get("_meta") or {}).get("yi", {}).get("replayTo"):
                frame["params"]["_meta"]["yi"]["replayTo"] = "another-client"
        with self.assertRaises(yi_sdk.Failed) as fanned:
            pipe.run(core.entries(self.cursor()))
        self.assertIn("did not send the replay to this client alone", str(fanned.exception))
        self.assertEqual(core.feeds, [])

    def old_daemon(self, delete_answered):
        """The recording's daemon predates the words and answers `session/new` without holding them."""
        pipe = Replay("attach_created_turn")
        pipe.requests.insert(2, {"jsonrpc": "2.0", "id": "d1", "method": "session/delete"})
        made = next(n for n, f in enumerate(pipe.incoming) if "sessionId" in (f.get("result") or {}))
        answer = [{"jsonrpc": "2.0", "id": "d1", "result": {}}] if delete_answered else []
        pipe.incoming = pipe.incoming[:made + 1] + answer
        core = _core.Core({"cwd": "/scratch/attach_turn/repo", "deny_read": "secret.txt", "tokens": 9}, attached=True)
        pipe.run(core.hello())
        with self.assertRaises(yi_sdk.Failed) as old:
            pipe.run(core.join(None))
        deleted = [f["params"]["sessionId"] for f in pipe.sent if f.get("method") == "session/delete"]
        self.assertEqual(deleted, [core.sid])
        return str(old.exception), core.sid

    def test_a_daemon_that_ignores_the_words_has_its_session_deleted_and_is_named(self):
        # Dies with a session opened wider than asked handed to the program.
        said, sid = self.old_daemon(delete_answered=True)
        self.assertIn(f"deny_read, tokens: this yi", said)
        self.assertIn(f"opened session {sid} without them", said)
        self.assertTrue(said.endswith("the session was deleted"), said)

    def test_a_delete_that_fails_says_the_session_is_still_there_unwalled_and_how_to_remove_it(self):
        # Dies with "deleted" said of a session that stayed on disk without its wall.
        said, sid = self.old_daemon(delete_answered=False)
        self.assertNotIn("was deleted", said)
        self.assertIn("still exists WITHOUT the words", said)
        self.assertIn(f"`yi sessions rm {sid}`", said)


def said(stored):
    message = getattr(stored.entry, "message", None)
    return "".join(getattr(c, "text", "") or "" for c in getattr(message, "content", None) or ())


class Queue(unittest.TestCase):
    def test_two_queued_prompts_each_answer_their_own_run_after_the_one_ahead(self):
        pipe, core = Replay("queued"), _core.Core({"cwd": "/scratch/queued/repo"})
        pipe.run(core.open())
        turn = pipe.run(core.start("Wait for go."))
        queued = [pipe.run(core.queue(text)) for text in ("Then this.", "And this.")]
        answers = [pipe.run(core.finish(t)) for t in (turn, *queued)]
        pipe.run(core.close())
        self.assertEqual([q.queued for q in queued], [True, True])
        self.assertEqual([(a.text, a.final) for a in answers],
                         [("first done", "stop"), ("second done", "stop"), ("third done", "stop")])

    def test_a_refused_queue_raises_busy_and_leaves_no_turn(self):
        core = _core.Core({})
        core.sid = "s"
        refused = [{"jsonrpc": "2.0", "id": "sdk1", "error": {"code": -32000, "message": (
            "[…] nothing queued: 8 prompts already wait and QUEUE_CAP is 8; a slot frees when the next one's run "
            "starts (its user message), not when the run ahead answers; a cancel or `_yi/unqueue` drops them")}}]
        with self.assertRaises(yi_sdk.Busy) as raised:
            drive(core.queue("ninth"), refused)
        self.assertIn("QUEUE_CAP is 8", str(raised.exception))
        self.assertEqual(core.queued, [])


def drive(gen, frames):
    value = None
    while True:
        try:
            effect = gen.send(value)
        except StopIteration as stop:
            return stop.value
        value = frames.pop(0) if effect[0] == "read" and frames else True if effect[0] != "read" else None


class Leaks(unittest.TestCase):
    def test_a_dropped_turn_holds_nothing_and_leaves_the_queue_at_the_next_queue(self):
        core = _core.Core({})
        core.sid = "s"
        dropped = _core.TurnState({}, "s")
        dropped.replied({"messageId": "m1", "queuePlace": 1})
        dropped.feed({"sessionUpdate": "_yi/prompt_dropped", "messageId": "m1", "reason": "cancelled"})
        for _ in range(100):
            dropped.feed({"sessionUpdate": "_yi/event", "event": {"type": "agent_start"}})
        core.queued = [dropped]
        fresh = drive(core.queue("again"), [{"jsonrpc": "2.0", "id": "sdk1", "result": {"messageId": "m2"}}])
        self.assertEqual((dropped.held, core.queued), ([], [fresh]))


class Since(unittest.TestCase):
    def requested(self):
        sent = [e["frame"] for e in frames("since") if e["dir"] == "out" and e["frame"].get("method") == "session/resume"]
        return [r["params"]["_meta"]["yi"].get("replayAfter") for r in sent]

    def test_a_cursor_resume_mid_turn_yields_each_stored_entry_once_in_the_stores_order(self):
        cursor, unknown, _ = self.requested()
        pipe, core = Replay("since"), _core.Core({"cwd": "/scratch/since/repo"})
        pipe.run(core.open())
        pipe.run(core.finish(pipe.run(core.start("One."))))
        turn = pipe.run(core.start("Wait for go."))
        feed, seen = pipe.run(core.entries(cursor)), []
        while not seen or said(seen[-1]) != "two done":
            seen.append(pipe.run(core.stored(feed)))
        self.assertEqual(pipe.run(core.finish(turn)).text, "two done")
        with self.assertRaises(yi_sdk.Failed) as refused:
            pipe.run(core.entries(unknown))
        self.assertIn(f"holds no entry {unknown}", str(refused.exception))
        store = [stored.id for stored in pipe.run(core.entries(0)).out]
        ids = [stored.id for stored in seen]
        self.assertEqual(ids, store[store.index(cursor) + 1:][:len(ids)])
        self.assertIsInstance(seen[-1].entry, _wire.Entry.Message)

    def entries(self):
        last = [u for u in updates("since") if u.get("sessionUpdate") == "_yi/replay"][-1]
        return last["entries"]

    def test_a_commit_read_during_the_replay_lands_after_it_once(self):
        a, b, c, d = self.entries()[:4]
        feed = _core.Entries(a["id"])
        # Invariant: the replay's snapshot holds b and c; d committed after it, its frame ahead of the replay's.
        feed.take({"sessionUpdate": "_yi/committed", "entry": d})
        feed.take({"sessionUpdate": "_yi/replay", "entries": [b, c]})
        feed.take({"sessionUpdate": "_yi/committed", "entry": c, "ancestors": [b]})
        feed.settle()
        feed.take({"sessionUpdate": "_yi/committed", "entry": d})
        self.assertEqual([feed.next().id for _ in range(len(feed.out))], [b["id"], c["id"], d["id"]])

    def test_a_capped_commit_raises_with_kept_total_and_the_cursor_to_resume_from(self):
        (capped,) = updates("capped")
        a = self.entries()[0]
        feed = _core.Entries(0)
        feed.take({"sessionUpdate": "_yi/replay", "entries": [a]})
        feed.settle()
        feed.take(capped)
        self.assertEqual(feed.next().id, a["id"])
        with self.assertRaises(yi_sdk.EntriesCut) as cut:
            feed.next()
        self.assertEqual((cut.exception.kept, cut.exception.total, cut.exception.cursor),
                         (512, 515, a["id"]))
        self.assertIn("replay frame caps 512 entries", str(cut.exception))
        uncut = _core.Entries(0)
        uncut.settle()
        for update in updates("since"):
            uncut.take(update)
        self.assertTrue(uncut.out)
        self.assertTrue(all(isinstance(item, _core.Stored) for item in uncut.out))

    def test_a_yi_that_ignores_the_cursor_is_named_too_old_not_replayed_from_the_start(self):
        a, b = self.entries()[:2]
        core = _core.Core({})
        core.sid, core.info = "s", {"version": "0.1240.0"}
        full = [{"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s", "update": {
                    "sessionUpdate": "_yi/replay", "entries": [a, b], "from": 0, "replayedTo": 2}}},
                {"jsonrpc": "2.0", "id": "sdk1", "result": {}}]
        with self.assertRaises(yi_sdk.Failed) as old:
            drive(core.entries(a["id"]), full)
        self.assertIn("this yi (0.1240.0) replayed from the first entry", str(old.exception))
        self.assertEqual(core.feeds, [])

    def live(self, feed, n):
        row = self.entries()[0]
        for at in range(n):
            feed.take({"sessionUpdate": "_yi/committed", "entry": {**row, "id": f"live-{at}"}})

    def test_an_unread_feed_holds_feed_cap_live_entries_and_closes_one_past_with_a_notice(self):
        full = _core.Entries(0)
        full.settle()
        self.live(full, _core.FEED_CAP)
        self.assertEqual(len([full.next() for _ in range(_core.FEED_CAP)]), _core.FEED_CAP)
        over = _core.Entries(0)
        over.take({"sessionUpdate": "_yi/replay", "entries": self.entries()[:2]})
        over.settle()
        self.live(over, _core.FEED_CAP + 1)
        self.live(over, 5)
        self.assertEqual([over.next().id for _ in range(2)], [e["id"] for e in self.entries()[:2]])
        with self.assertRaises(yi_sdk.EntriesCut) as cut:
            over.next()
        self.assertEqual((cut.exception.kept, cut.exception.total, cut.exception.cursor),
                         (0, _core.FEED_CAP + 1, self.entries()[1]["id"]))
        self.assertIn(f"FEED_CAP ({_core.FEED_CAP})", str(cut.exception))
        self.assertEqual(over.out, [], "a closed feed kept taking entries")


if __name__ == "__main__":
    unittest.main()
