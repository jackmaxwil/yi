"""The Answer's truthiness and require(), schema-from-class, and the generated wire classes."""
import dataclasses, json, pathlib, sys, typing, unittest

import yi_sdk
from yi_sdk import _schema

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent))
import gen_wire  # noqa: E402


@dataclasses.dataclass
class Risk:
    file: str
    line: int
    why: str = ""


class Finding(typing.TypedDict):
    path: str
    claim: typing.NotRequired[str]


def answer(final, text="done"):
    return yi_sdk.Answer(text, None, final, None, 0.0, "s")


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


class SchemaFromClass(unittest.TestCase):
    def test_a_list_of_dataclasses(self):
        self.assertEqual(_schema.schema_of(list[Risk]), {"type": "array", "items": {
            "type": "object", "properties": {"file": {"type": "string"}, "line": {"type": "integer"},
                                             "why": {"type": "string"}}, "required": ["file", "line"]}})

    def test_a_typed_dict_keeps_its_required_keys(self):
        self.assertEqual(_schema.schema_of(Finding)["required"], ["path"])

    def test_a_schema_dict_passes_through(self):
        self.assertEqual(_schema.schema_of({"type": "integer"}), {"type": "integer"})

    def test_the_schema_is_one_yis_validator_accepts(self):
        allowed = {"type", "properties", "required", "items", "enum"}

        def keys(schema):
            yield from schema
            for sub in schema.get("properties", {}).values():
                yield from keys(sub)
            if "items" in schema:
                yield from keys(schema["items"])
        self.assertLessEqual(set(keys(_schema.schema_of(list[Risk | None] | None))), allowed)

    def test_a_reply_becomes_an_instance_and_a_wrong_one_says_where(self):
        value, why = _schema.value_of(list[Risk], 'Here:\n```json\n[{"file": "a.rs", "line": 3}]\n```')
        self.assertEqual((value, why), ([Risk("a.rs", 3)], None))
        value, why = _schema.value_of(list[Risk], '[{"file": "a.rs", "line": "3"}]')
        self.assertEqual((value, why), (None, "$[0].line: expected integer, found str"))
        self.assertEqual(_schema.value_of(Risk, "no json here")[0], None)

    def test_a_bool_is_not_an_integer(self):
        self.assertIsNotNone(_schema.check({"type": "integer"}, True))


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
