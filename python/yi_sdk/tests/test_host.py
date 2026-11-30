"""Child verbs' replies and refusals as the binary recorded them (crates/types/tests/fixtures/acp/host),
and `@yi.tool`'s checks at decoration time, with no binary."""
import dataclasses, json, pathlib, unittest

import yi_sdk
from yi_sdk import _core

HOST = pathlib.Path(__file__).resolve().parents[3] / "crates/types/tests/fixtures/acp/host/host-v1.jsonl"


def recorded():
    """(verb, payload, reply frame) per recorded `_yi/host` exchange."""
    lines = [json.loads(line) for line in HOST.read_text().splitlines()]
    return [(q["params"]["verb"], q["params"].get("payload"), r) for q, r in zip(lines[::2], lines[1::2])]


def answered(core, gen, reply):
    """Runs `gen`, answering its one request with `reply` under the id the core chose."""
    value, sent = None, []
    while True:
        try:
            effect = gen.send(value)
        except StopIteration as stop:
            return stop.value, sent
        if effect[0] == "send":
            sent.append(json.loads(effect[1]))
            value = True
        else:
            value = {**reply, "id": sent[-1]["id"]}


class HostReplies(unittest.TestCase):
    def setUp(self):
        self.core = _core.Core({"cwd": "/scratch"})
        self.core.sid = "s1"

    def test_each_recorded_refusal_raises_its_kind_with_the_hosts_own_message(self):
        kinds = {}
        for verb, payload, reply in recorded():
            if "error" in reply:
                with self.assertRaises(Exception) as raised:
                    answered(self.core, self.core.host(verb, payload or {}, "X"), reply)
                self.assertEqual(str(raised.exception), reply["error"]["message"])
                kinds.setdefault(reply["error"]["code"], set()).add(type(raised.exception))
        self.assertEqual(kinds, {-32001: {yi_sdk.NotYet}, -32002: {yi_sdk.Failed}, -32602: {yi_sdk.Failed}})

    def test_a_wait_caps_refusal_is_busy_so_a_program_can_back_off(self):
        # Built by crates/acp/src/host.rs `busy` as the daemon answers a client's ninth open wait: no
        # SDK program holds two waits at once on one connection, so no run records it.
        message = ("busy: 8 rlm.wait requests are open, at the per-client cap of 8; a slot frees when one answers, "
                   "or when this client disconnects, or on session/cancel, session/close or session/delete")
        with self.assertRaises(yi_sdk.Busy) as raised:
            answered(self.core, self.core.wait(1, None), {"error": {"code": -32000, "message": message}})
        self.assertEqual((str(raised.exception), isinstance(raised.exception, yi_sdk.Failed)), (message, True))

    def test_each_recorded_reply_reads_by_attribute_and_by_key(self):
        verbs = {verb: reply["result"] for verb, _, reply in recorded() if "result" in reply}
        spawned, _ = answered(self.core, self.core.child_run("say hi", {"name": "kid"}), {"result": verbs["rlm.run"]})
        waited, sent = answered(self.core, self.core.wait(5, None), {"result": verbs["rlm.wait"]})
        kids, _ = answered(self.core, self.core.list_subagents(), {"result": verbs["rlm.list_subagents"]})
        self.assertEqual((spawned.name, spawned["rlm_child_id"]), ("kid", "sub-a2413fbf"))
        self.assertEqual((waited.state, waited["changed"], waited.clamped), ("settled", ("kid",), False))
        self.assertEqual(sent[0]["params"], {"sessionId": "s1", "verb": "rlm.wait", "payload": {"timeout_ms": 5000}})
        self.assertEqual([(k.session_name, k.status) for k in kids], [("kid", "finished")])
        with self.assertRaises(KeyError):
            spawned["missing"]

    def test_run_sends_only_the_keywords_rlm_run_takes_and_a_schema_class_as_its_schema(self):
        @dataclasses.dataclass
        class Found:
            answer: int
        with self.assertRaises(TypeError):
            next(self.core.child_run("x", {"context_keys": ["a"]}))
        _, sent = answered(self.core, self.core.child_run("x", {"schema": Found}), {"result": {}})
        self.assertEqual(sent[0]["params"]["payload"]["kwargs"]["schema"],
                         {"type": "object", "properties": {"answer": {"type": "integer"}}, "required": ["answer"]})


class Tools(unittest.TestCase):
    def test_the_declaration_comes_from_the_name_docstring_and_hints(self):
        @yi_sdk.tool(timeout=2.5)
        def lookup(city: str, units: list[str] | None = None) -> str:
            """Weather for a city."""
        self.assertEqual(lookup.declaration, {
            "name": "lookup", "description": "Weather for a city.", "timeoutMs": 2500,
            "inputSchema": {"type": "object", "required": ["city"],
                            "properties": {"city": {"type": "string"}, "units": {"type": "array", "items": {"type": "string"}}}}})
        self.assertEqual(_core.Core({"tools": [lookup]}).meta()["_meta"]["yi"]["tools"], [lookup.declaration])

    def test_what_yi_or_the_schema_conversion_would_refuse_is_refused_at_decoration(self):
        def unhinted(city): ...
        def splat(*cities: str): ...
        def odd(city: complex): ...
        def fine(city: str): ...
        for fn, name in ((unhinted, None), (splat, None), (odd, None), (fine, "a b"), (fine, "x" * 65)):
            with self.subTest(fn=fn.__name__, name=name), self.assertRaises((TypeError, ValueError)):
                yi_sdk.tool(fn, name=name)
        self.assertEqual(yi_sdk.tool(fine, name="x" * 64).name, "x" * 64)

    def test_a_reply_is_text_compact_json_or_the_exceptions_type_and_message(self):
        result = lambda ok, value: json.loads(_core.tool_reply("t1", ok, value))["result"]
        self.assertEqual(result(True, "Oslo: 4C"), {"content": [{"type": "text", "text": "Oslo: 4C"}]})
        self.assertEqual(result(True, {"a": [1, 2]})["content"][0]["text"], '{"a":[1,2]}')
        self.assertEqual(result(False, ValueError("no city")),
                         {"content": [{"type": "text", "text": "ValueError: no city"}], "isError": True})
        self.assertTrue(result(True, object())["isError"])


if __name__ == "__main__":
    unittest.main()
