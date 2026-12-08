"""A turn's end read from constructed frames in the wire's shapes: which record ends it, what its
Answer holds, and how a `schema=` type becomes a JSON schema and a checked answer becomes that type."""
import dataclasses, json, os, pwd, random, unittest
from unittest import mock

import yi_sdk
from yi_sdk import _core

import scratch


def usage(total, cost=0.0):
    return {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": total,
            "cost": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": cost}}


def said(text, total=0, cost=0.0):
    return {"sessionUpdate": "_yi/event", "event": {"type": "message_end", "message": {
        "role": "assistant", "content": [{"type": "text", "text": text}], "api": "faux", "provider": "faux",
        "model": "faux-1", "usage": usage(total, cost), "stopReason": "stop", "timestamp": 0}}}


def idle(record=None):
    update = {"sessionUpdate": "state_update", "state": "idle", "stopReason": "end_turn"}
    return {**update, "_meta": {"yi": {"turn": record}}} if record is not None else update


def record(*ids, total=1000, cost=2.0, **extra):
    return {"messageIds": list(ids), "end": "stop", "kind": "stop", "usage": usage(total, cost), **extra}


def mine(msg="m1", schema=None):
    turn = _core.TurnState({}, "s", schema=schema)
    turn.replied({"messageId": msg})
    turn.feed({"sessionUpdate": "user_message", "messageId": msg})
    return turn


class Matching(unittest.TestCase):
    def test_the_record_wins_over_the_stream_sum_and_is_never_added_to_it(self):
        turn = mine()
        turn.feed(said("hi", 5, 0.5))
        turn.feed(idle(record("m1")))
        a = turn.end()
        self.assertEqual((a.usage.total_tokens, a.cost), (1000, 2.0))
        bare = mine()
        bare.feed(said("hi", 5, 0.5))
        bare.feed(idle())
        self.assertEqual((bare.end().usage.total_tokens, bare.answer.cost), (5, 0.5))

    def test_a_record_naming_the_prompt_ends_it_even_before_its_user_message(self):
        turn = _core.TurnState({}, "s")
        turn.replied({"messageId": "m1", "queuePlace": 1})
        turn.feed(idle(record("m0", "m1")))
        self.assertTrue(turn.done)
        self.assertEqual(turn.end().usage.total_tokens, 1000)

    def test_another_prompts_record_does_not_end_this_turn(self):
        turn = mine()
        turn.feed(idle(record("m9", total=7)))
        self.assertFalse(turn.done, "a record naming only another prompt ended this turn")
        turn.feed(said("mine"))
        turn.feed(idle(record("m1", total=3)))
        self.assertEqual((turn.end().text, turn.answer.usage.total_tokens), ("mine", 3))

    def test_a_record_after_lost_events_ends_the_turn_reading_its_run(self):
        turn = mine()
        turn.feed(idle(record("m0", eventsDropped=4)))
        self.assertTrue(turn.done, "a record whose ids the gap cut short left the turn waiting")
        self.assertEqual(turn.end().events_dropped, 4)


class Endings(unittest.TestCase):
    def test_a_run_that_failed_on_a_spent_quota_ends_quota_not_error(self):
        turn = mine()
        turn.feed(idle(record("m1", end="error", kind="quota", message="the provider's quota is spent")))
        self.assertEqual((turn.end().final, turn.answer.error), ("quota", "the provider's quota is spent"))

    def test_a_root_stopped_at_its_token_limit_ends_lease_spent_not_cancelled(self):
        # The record `yi acp --tokens` writes: the abort at the limit must not read as the caller's cancel.
        said = "it spent its 99 token limit (--tokens): no tool call or model request past it runs"
        turn = mine()
        turn.feed(idle(record("m1", end="aborted", kind="lease_spent", message=said)))
        self.assertEqual((turn.end().final, turn.answer.error, bool(turn.answer)), ("lease_spent", said, False))

    def test_a_schema_turn_that_ends_with_no_record_is_an_error(self):
        turn = mine(schema=list)
        turn.binary = "0.1100.0"
        turn.feed(said("[]"))
        turn.feed(idle())
        a = turn.end()
        self.assertEqual((a.final, a.value, bool(a)), ("error", None, False))
        self.assertIn("did not answer the schema", a.error)
        self.assertIn("0.1100.0", a.error)
        with self.assertRaises(yi_sdk.Failed):
            a.require()

    def test_a_checked_turn_whose_record_has_no_check_result_is_an_error(self):
        turn = mine()
        turn.binary, turn.check = "0.1100.0", ["cargo test"]
        turn.feed(said("all green"))
        turn.feed(idle(record("m1")))
        a = turn.end()
        self.assertEqual((a.final, a.check, bool(a)), ("error", None, False))
        self.assertIn("0.1100.0", a.error)
        self.assertIn("too old for check=", a.error)
        with self.assertRaises(yi_sdk.Failed):
            a.require()

    def test_a_schema_miss_names_the_hosts_reason_once(self):
        turn = mine(schema=dict)
        miss = "answer does not match --schema: $.n: expected integer, found string"
        turn.feed(idle(record("m1", kind="error", message="answer does not match --schema", answerError=miss)))
        self.assertEqual((turn.end().final, turn.answer.error), ("error", miss))

    def test_a_refused_prompt_carries_the_refusal(self):
        core, frames = _core.Core({}), [{"jsonrpc": "2.0", "id": "sdk1", "error": {
            "code": -32602, "message": "_meta.yi.schema: $.type: \"nonsense\" is not a JSON Schema type"}}]
        core.sid = "s"
        a = drive(core.finish(drive(core.start("x", {"type": "nonsense"}), frames)), frames)
        self.assertEqual((a.final, a.error), ("error", '_meta.yi.schema: $.type: "nonsense" is not a JSON Schema type'))

    def test_an_answer_that_does_not_build_ends_the_turn_with_an_error(self):
        @dataclasses.dataclass
        class Inner:
            x: int
        turn = mine(schema=dict[str, Inner])
        turn.feed(idle(record("m1", answer={"a": 5})))
        a = turn.end()
        self.assertEqual((a.final, a.value), ("error", None))
        self.assertIn("did not build", a.error)

    def test_stats_with_no_unknown_usage_flag_read_false(self):
        core, frames = _core.Core({}), [{"jsonrpc": "2.0", "id": "sdk1", "result": {
            "messageCount": 2, "cachedTokens": 0, "uncachedTokens": 4, "totalTokens": 4, "costTotal": 0.0}}]
        core.sid = "s"
        stats = drive(core.stats(), frames)
        self.assertIsInstance(stats, yi_sdk.SessionStats)
        self.assertIs(stats.unknown_usage, False)


def drive(gen, frames):
    value = None
    while True:
        try:
            effect = gen.send(value)
        except StopIteration as stop:
            return stop.value
        value = True if effect[0] == "send" else frames.pop(0) if frames else None


@dataclasses.dataclass
class Leaf:
    n: int
    w: float = 0.5


@dataclasses.dataclass
class Tree:
    name: str
    leaves: list[Leaf]
    by_name: dict[str, Leaf]
    best: Leaf | None = None
    tags: list[str] = dataclasses.field(default_factory=list)
    flag: bool | None = None
    note: "str | None" = None
    seen: int = dataclasses.field(default=0, init=False)


@dataclasses.dataclass
class Rec:
    kids: "list[Rec]"


SHAPES = (int, float, str, bool, Leaf, Tree, list[Leaf], list[int], dict[str, Leaf], dict[str, int], int | None,
          Leaf | None, list[Tree], dict, list)


def value_of(shape, rng, depth=0):
    inner = _core._optional(shape)
    if inner is not None:
        return None if rng.random() < 0.3 else value_of(inner, rng, depth)
    if shape is int:
        return rng.randint(-5, 5)
    if shape is float:
        return rng.choice([0.25, -1.5, 3.0])
    if shape is str:
        return rng.choice(["", "a", "é€"])
    if shape is bool:
        return rng.random() < 0.5
    if shape in (dict, list):
        return shape()
    origin, args = getattr(shape, "__origin__", None), getattr(shape, "__args__", ())
    if origin is list:
        return [value_of(args[0], rng, depth + 1) for _ in range(rng.randint(0, 2 if depth < 2 else 0))]
    if origin is dict:
        return {f"k{i}": value_of(args[1], rng, depth + 1) for i in range(rng.randint(0, 2 if depth < 2 else 0))}
    hints = __import__("typing").get_type_hints(shape)
    made = shape(**{f.name: value_of(hints[f.name], rng, depth + 1) for f in dataclasses.fields(shape) if f.init})
    return made


def as_json(value):
    if dataclasses.is_dataclass(value):
        return {f.name: as_json(getattr(value, f.name)) for f in dataclasses.fields(value)
                if f.init and getattr(value, f.name) is not None}
    if isinstance(value, list):
        return [as_json(v) for v in value]
    if isinstance(value, dict):
        return {k: as_json(v) for k, v in value.items()}
    return value


class Conversion(unittest.TestCase):
    def test_every_value_of_a_supported_shape_survives_json_and_builds_back_equal(self):
        rng = random.Random(2468)
        for shape in SHAPES:
            _core.json_schema(shape)
            for _ in range(40):
                value = value_of(shape, rng)
                self.assertEqual(_core.typed(shape, json.loads(json.dumps(as_json(value)))), value, shape)

    def test_the_schema_requires_what_the_type_requires_and_drops_what_init_skips(self):
        schema = _core.json_schema(Tree)
        self.assertEqual(schema["required"], ["name", "leaves", "by_name"])
        self.assertNotIn("seen", schema["properties"])
        self.assertEqual(schema["properties"]["best"], _core.json_schema(Leaf))
        self.assertEqual(_core.json_schema(int | None), {"type": "integer"})

    def test_an_unsupported_type_is_refused_by_name_before_anything_is_sent(self):
        @dataclasses.dataclass
        class Loop:
            kids: "list[Loop]"

        @dataclasses.dataclass
        class Unresolved:
            other: "Missing"  # noqa: F821

        class Plain:
            x: int
        for shape in (Rec, Loop, Unresolved, Plain, set[int], dict[int, str], tuple[int, int]):
            with self.subTest(shape), self.assertRaises(TypeError) as raised:
                _core.json_schema(shape)
            self.assertIn(getattr(shape, "__name__", str(shape)), str(raised.exception))
        core = _core.Core({})
        core.sid = "s"
        sent = []
        with self.assertRaises(TypeError):
            drive(core.start("x", Loop), sent)
        self.assertEqual(core.serial, 0, "a request was sent for a schema that cannot be built")


class Harness(unittest.TestCase):
    def test_the_live_harness_refuses_the_real_home_before_it_builds_anything(self):
        class Probe(scratch.Live):
            def runTest(self):
                pass
        real = pwd.getpwuid(os.getuid()).pw_dir
        with mock.patch.object(scratch, "OUTER_HOME", real), mock.patch.object(scratch, "place") as place:
            with self.assertRaises(AssertionError) as raised:
                Probe().setUp()
        self.assertIn("refusing to run with the real HOME", str(raised.exception))
        place.assert_not_called()


if __name__ == "__main__":
    unittest.main()
