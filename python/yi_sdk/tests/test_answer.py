"""The Answer's truthiness and require(), schema-from-class, and the generated wire classes."""
import dataclasses, json, os, pathlib, sys, typing, unittest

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
        allowed = {"type", "properties", "required", "items", "enum", "anyOf"}

        def keys(schema):
            yield from schema
            for sub in [*schema.get("properties", {}).values(), *schema.get("anyOf", ())]:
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


    def test_an_optional_field_is_nullable_and_a_null_reply_validates(self):
        @dataclasses.dataclass
        class Maybe:
            x: int | None = None
        self.assertEqual(_schema.schema_of(Maybe)["properties"]["x"], {"anyOf": [{"type": "integer"}, {"type": "null"}]})
        self.assertEqual(_schema.value_of(Maybe, '{"x": null}'), (Maybe(None), None))
        self.assertEqual(_schema.value_of(Maybe, '{"x": 4}'), (Maybe(4), None))
        self.assertIsNotNone(_schema.value_of(Maybe, '{"x": "four"}')[1])

    def test_an_enum_matches_by_type_and_any_fence_language_is_read(self):
        self.assertIsNotNone(_schema.check({"enum": [1]}, True))
        self.assertIsNone(_schema.check({"enum": ["a", 1]}, 1))
        self.assertEqual(_schema.extract('Here.\n```JSON\n{"a": 1}\n```'), {"a": 1})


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
