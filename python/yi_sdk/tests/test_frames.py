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
            return effect[1](effect[2])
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
        frame = dict(self.incoming.pop(0))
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
        self.assertEqual((asked[0].question, asked[0].options), ("Which driver?", ("postgres", "sqlite")))
        self.assertEqual(pipe.sent[-2]["params"]["prompt"][0]["text"], "postgres")
        self.assertEqual((a.final, a.text, a.asked), ("stop", "Using postgres.", ()))

    def test_with_no_on_ask_a_question_ends_the_turn_asked(self):
        turn = _core.TurnState({}, "s")
        for update in updates("ask_user"):
            if not turn.done:
                turn.feed(update)
        a = turn.end()
        self.assertEqual((a.final, a.asked[0].question), ("asked", "Which driver?"))

    def test_events_are_typed_and_text_deltas_are_the_reply(self):
        turn = _core.TurnState({}, "s")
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


if __name__ == "__main__":
    unittest.main()
