"""Child verbs' replies and refusals as the binary recorded them (crates/types/tests/fixtures/acp/host),
and `@yi.tool`'s checks at decoration time, with no binary."""
import asyncio, dataclasses, json, pathlib, socket, threading, types, unittest

import yi_sdk
import yi_sdk.aio
from yi_sdk import _core

HOST = pathlib.Path(__file__).resolve().parents[3] / "crates/types/tests/fixtures/acp/host/host-v3.jsonl"


def exchanges(host=HOST):
    """(request, reply) frame per recorded `_yi/host` exchange."""
    lines = [json.loads(line) for line in host.read_text().splitlines()]
    return zip(lines[::2], lines[1::2])


def recorded(host=HOST):
    """(verb, payload, reply frame) per recorded `_yi/host` exchange."""
    return [(q["params"]["verb"], q["params"].get("payload"), r) for q, r in exchanges(host)]


def by_id(name):
    """Each recorded `_yi/host` reply frame in the fixture `name`, by its request id."""
    return {q["id"]: r for q, r in exchanges(HOST.with_name(name))}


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
        message = ("busy: 8 blocking requests (rlm.wait, agent_message.request, rlm.receive) are open, at the "
                   "per-client cap of 8; a slot frees when one answers, "
                   "or when this client disconnects, or on session/cancel, session/close or session/delete")
        with self.assertRaises(yi_sdk.Busy) as raised:
            answered(self.core, self.core.wait(1, None), {"error": {"code": -32000, "message": message}})
        self.assertEqual((str(raised.exception), isinstance(raised.exception, yi_sdk.Failed)), (message, True))

    def test_each_recorded_reply_reads_by_attribute_and_by_key(self):
        verbs = {verb: reply["result"] for verb, _, reply in recorded() if "result" in reply}
        spawned, _ = answered(self.core, self.core.child_run("say hi", {"name": "kid"}), {"result": verbs["rlm.run"]})
        waited, sent = answered(self.core, self.core.wait(5, None), {"result": verbs["rlm.wait"]})
        kids, _ = answered(self.core, self.core.list_subagents(), {"result": verbs["rlm.list_subagents"]})
        self.assertEqual((spawned.name, spawned["rlm_child_id"]), ("kid", "sub-68ea7b90"))
        self.assertEqual((waited.state, waited["changed"], waited.clamped), ("settled", ("kid",), False))
        self.assertEqual(sent[0]["params"], {"sessionId": "s1", "verb": "rlm.wait", "payload": {"timeout_ms": 5000}})
        self.assertEqual([(k.session_name, k.status) for k in kids], [("kid", "finished")])
        with self.assertRaises(KeyError):
            spawned["missing"]

    def test_each_recorded_mail_and_child_reply_reads_as_the_kernels_does(self):
        verbs = {verb: reply["result"] for verb, _, reply in recorded() if "result" in reply}
        reply = lambda gen, verb: answered(self.core, gen, {"result": verbs[verb]})
        asked, sent = reply(self.core.request("kid", "what is the answer?", 400), "agent_message.request")
        got, waited = reply(self.core.receive(0), "rlm.receive")
        gone, _ = reply(self.core.delete_subagent("kid"), "rlm.delete_subagent")
        agents, _ = reply(self.core.list_agents(), "agent_message.list_agents")
        receipts, mailed = reply(self.core.mail("kid", "note this", False, {"kind": None}), "agent_message.send")
        attached, _ = reply(self.core.service("svc", "answer each request", 3, {}), "rlm.service")
        self.assertEqual(sent[0]["params"]["payload"], {"target": "kid", "message": "what is the answer?", "timeout_ms": 400000})
        self.assertEqual((asked.reply, asked.envelope["from"], asked.envelope.to, asked.clamped, asked.timeout_ms),
                         ("the answer is 42", "kid", "parent", True, 300000))
        self.assertEqual((tuple(got), got.timeout_ms, got.clamped, waited[0]["params"]["payload"]), ((), 1000, True, {"timeout_ms": 0}))
        self.assertEqual((gone.session_name, gone.status), ("kid", "finished"))
        self.assertEqual([(a.name, a.role, a.status) for a in agents], [("parent", "parent", None), ("kid", "child", "completed")])
        self.assertEqual((receipts.receipts[0].state, receipts.receipts[0]["presented"][:24]), ("inboxed", "when its next turn start"))
        self.assertEqual(mailed[0]["params"]["payload"], {"target": "kid", "message": "note this", "followup": False})
        self.assertEqual((attached.name, attached.attached, attached["attached"]), ("svc", True, True))
        with self.assertRaises(ValueError):
            next(self.core.request("kid", "", 1))
        with self.assertRaises(ValueError):
            next(self.core.service("svc", "x", -1, {}))
        with self.assertRaises(TypeError):
            next(self.core.service("svc", "x", 3, {"isolation": "worktree"}))

    def test_each_recorded_tree_and_memory_reply_reads_as_the_kernels_does(self):
        verbs = {}
        for verb, payload, frame in recorded():
            verbs.setdefault(verb, frame["result"]) if "result" in frame else None
        reply = lambda gen, verb: answered(self.core, gen, {"result": verbs[verb]})
        fork, forked = reply(self.core.tree_fork("self", "fx", None, None), "tree.fork")
        diff, diffed = reply(self.core.tree("diff", "fx", {"against": None, "path": None}, "HostTreeDiff"), "tree.diff")
        merge, _ = reply(self.core.tree("merge", "fx", {"others": []}, "HostTreeMerge"), "tree.merge")
        saved, _ = reply(self.core.memory("save", {"markdown": "---", "fields": None}, "HostMemorySaved"), "memory.save")
        note, _ = reply(self.core.memory("read", {"name": "first", "scope": None}, "HostMemoryNote"), "memory.read")
        hits, searched = reply(self.core.memory("search", {"query": "hook", "scope": None, "limit": None},
                                                "HostMemoryHits"), "memory.search")
        self.assertEqual((forked[0]["params"]["payload"], fork.name, len(fork.base)), ({"from": "self", "name": "fx"}, "fx", 40))
        self.assertEqual((diffed[0]["params"]["payload"], diff.summary, diff.would_conflict, diff.patch),
                         ({"tree": "fx"}, "2 files differ", [], None))
        self.assertEqual((merge.summary, merge.conflicts), ("merged 0 of 0", ()))
        self.assertEqual((saved.kind, saved["type"], note.text, note.kind), ("project", "project", "body of first", "project"))
        self.assertEqual((searched[0]["params"]["payload"], hits.total, [h.name for h in hits.hits]), ({"query": "hook"}, 0, []))
        cut = [frame["result"] for verb, _, frame in recorded() if verb == "memory.search" and "notice" in frame.get("result", {})]
        self.assertEqual(cut[0]["notice"], "[1 of 2 notes · limit 1 · memory.search(\"hook\", limit=2) for all]")

    def test_each_recorded_standing_work_reply_reads_as_the_kernels_does(self):
        frames = by_id("host-v6.jsonl")
        reply = lambda gen, rid: answered(self.core, gen, frames[rid])
        watchers, listed = reply(self.core.host("rlm_watch.list", {}, "Vec<Job>", "watchers"), "s0")
        plan, viewed = reply(self.core.plan_op("view", None, None, None, None), "s10")
        status, _ = reply(self.core.host("compact.status", {}, "HostCompactStatus"), "s13")
        self.assertEqual((watchers, listed[0]["params"]["payload"]), ((), {}))
        self.assertEqual((plan.ok, plan.revision, plan.refusal["kind"]), (False, None, "no_plan"))
        self.assertEqual(sorted(viewed[0]["params"]["payload"]), ["op", "request_id"])
        self.assertEqual((status.context_window, status.percent, status.scheduled), (128000, 0, False))
        with self.assertRaises(yi_sdk.NotYet) as resumed:
            reply(self.core.job("rlm_heartbeat.update", "rhb-nope", "Job", "job", status="resume"), "s6")
        with self.assertRaises(yi_sdk.Failed) as unknown:
            reply(self.core.job("rlm_watch.cancel", "watch-nope", "HostWatchCancelled", None), "s4")
        self.assertIn("a resume runs and wakes the session again", str(resumed.exception))
        self.assertEqual(str(unknown.exception), 'no watcher with id "watch-nope" in this session')
        job = _core.decode("Job", {"id": "watch-1", "status": "active", "createdAt": 1})
        _, sent = answered(self.core, self.core.job("rlm_watch.show", job, "Job", "watcher"), {"result": {}})
        self.assertEqual(sent[0]["params"]["payload"], {"id": "watch-1"})

    def test_each_recorded_command_verb_reply_reads_as_the_kernels_does(self):
        frames = by_id("host-v8.jsonl")
        reply = lambda gen, rid: answered(self.core, gen, frames[rid])
        watcher, watched = reply(self.core.arm_watch("false", {"every": 3600, "fail_probe": None}), "k0")
        job, subscribed = reply(self.core.subscribe("clock://every 1h", {"label": "tick"}, {}), "k4")
        check, checked = reply(self.core.tree_check("self", "true", None), "k8")
        goal, _ = reply(self.core.goal_create("ship it", 1000, None, None), "k11")
        self.assertEqual((watcher.watcher["spec"]["probe"], watched[0]["params"]["payload"]),
                         ("false", {"probe": "false", "everyMs": 3600000}))
        self.assertEqual((job.job.label, job["job"].status, subscribed[0]["params"]["payload"]),
                         ("tick", "active", {"address": "clock://every 1h", "label": "tick", "prompt": "tick"}))
        self.assertEqual((check.state, check.exit_code, check.next, checked[0]["params"]["payload"]),
                         ("green", 0, None, {"tree": "self", "cmd": "true"}))
        self.assertEqual((goal.status, goal.token_budget), ("active", 1000))
        with self.assertRaises(yi_sdk.NotYet) as adapter:
            reply(self.core.subscribe("webhook://hook", {"label": "p"}, {}), "k5")
        with self.assertRaises(yi_sdk.NotYet) as unbudgeted:
            reply(self.core.goal_create("ship it", None, None, None), "k10")
        self.assertIn("an installed adapter runs on the host outside the sandbox", str(adapter.exception))
        self.assertIn("names a token_budget of 1 to GOAL_TOKENS_MAX", str(unbudgeted.exception))

    def test_heartbeat_sends_the_command_and_returns_the_confirmation_text(self):
        text, sent = answered(self.core, self.core.heartbeat("--every 10m check on the build"),
                               {"result": {"text": "a heartbeat every 10m"}})
        self.assertEqual(sent[0]["params"], {"sessionId": "s1", "command": "--every 10m check on the build"})
        self.assertEqual(text, "a heartbeat every 10m")

    def test_an_empty_command_asks_for_status(self):
        text, sent = answered(self.core, self.core.heartbeat(""),
                              {"result": {"text": "the heartbeat is off"}})
        self.assertEqual(sent[0]["params"], {"sessionId": "s1", "command": ""})
        self.assertEqual(text, "the heartbeat is off")

    def test_heartbeat_error_reply_raises_failed_with_the_hosts_message(self):
        with self.assertRaises(yi_sdk.Failed) as raised:
            answered(self.core, self.core.heartbeat("--every 5m"),
                     {"error": {"code": -32602, "message": "Usage: /heartbeat [--every <interval> | <minute hour day month weekday>] [--steer|--follow-up] <instruction>"}})
        self.assertEqual(str(raised.exception), "_yi/heartbeat: Usage: /heartbeat [--every <interval> | <minute hour day month weekday>] [--steer|--follow-up] <instruction>")

    def test_each_recorded_plan_reply_reads_as_the_kernels_plan_does(self):
        frames = by_id("host-v10.jsonl")
        run = lambda rid: lambda gen: answered(self.core, gen, frames[rid])[0]
        plan, sent = answered(self.core, yi_sdk.plan.opened(run("q0"), self.core, "rec", "q0"), frames["q0"])
        self.assertEqual((plan.id, plan.revision, sent[0]["params"]["payload"]),
                         ("rec", 1, {"request_id": "q0", "op": "init", "args": {"goal": "rec", "todos": []}}))
        plan._doc = frames["q2"]["result"]["plan"]
        plan._run = run("q3")
        blocked = plan["a"].block("user", "n")
        self.assertEqual((blocked.key, plan._doc["todos"][0]["state"]), ("a", "blocked"))
        refusals = {}
        for rid, step in (("q8", lambda p: p["a"]._op("accepted_by_user", note="n")),
                          ("q9", lambda p: p["a"].block({"watch": {"probe": "false", "everyMs": 59000}}, "n")),
                          ("q10", lambda p: p._run(p._step("set", {"rows": []}))),
                          ("q16", lambda p: p._run(p._step("append", {"todos": [
                              {"label": "g", "delegation": yi_sdk.Reader().note_blobs()[0]}]}))),
                          ("q17", lambda p: run("q17")(yi_sdk.plan.opened(run("q17"), self.core, "again")))):
            plan._run = run(rid)
            with self.assertRaises(Exception) as raised:
                step(plan)
            refusals[rid] = (type(raised.exception).__name__, getattr(raised.exception, "kind", None))
        self.assertEqual(refusals, {"q8": ("PlanError", "not_owner"), "q9": ("Refused", "denied"),
                                    "q10": ("NotYet", None), "q16": ("PlanError", "bad_args"),
                                    "q17": ("PlanError", "not_owner")})
        self.assertEqual(yi_sdk.Reader(budget=1000).note_blobs()[0]["spec"]["budget"], 1000)
        self.assertIn("CLIENT_FLOOR_MS", frames["q9"]["result"]["refusal"]["message"])

    def test_each_recorded_worktree_reply_reads_as_the_kernels_does(self):
        frames = by_id("host-v11.jsonl")
        reply = lambda gen, rid: answered(self.core, gen, frames[rid])
        red, sent = reply(self.core.merge_worktree("wt", "false"), "w3")
        landed, _ = reply(self.core.merge_worktree("wm", None), "w5")
        gone, dropped = reply(self.core.discard_worktree("wd", False), "w6")
        self.assertEqual((red.merged, red["check"]["exit"], red.files, sent[0]["params"]["payload"]),
                         (False, 1, (), {"target": "wt", "check": "false"}))
        self.assertEqual((landed.merged, landed.published, landed.next), (True, "fast_forward", None))
        self.assertEqual((gone.discarded, dropped[0]["params"]["payload"]), (True, {"target": "wd", "force": False}))
        with self.assertRaises(yi_sdk.Failed) as unmerged:
            reply(self.core.merge_worktree("wt", None), "w4")
        self.assertIn("has no worktree", str(unmerged.exception))

    def test_a_contract_renders_as_the_kernels_does_and_names_its_checker_by_content(self):
        wire, blobs = yi_sdk.contract(yi_sdk.cmd("make -s check", critical=True)).render("inline")
        checker = wire["items"][0]["decider"]["cmd"]["checker"]
        self.assertEqual(json.loads(blobs[0]["text"])["command"], "make -s check")
        self.assertEqual(checker["digest"], "sha256:" + __import__("hashlib").sha256(blobs[0]["text"].encode()).hexdigest())
        with self.assertRaises(ValueError):
            yi_sdk.schema("local://schema.json")
        self.assertEqual(yi_sdk.Writer(accept="make").accept.items[0].kind, "cmd")

    def test_only_an_ask_naming_a_request_in_flight_reaches_approve(self):
        ask = lambda patch, call_id: {"title": "bash requires permission", "description": f"x: {patch}",
                                      "subject": {"toolCall": {"toolCallId": call_id, "content": [
                                          {"type": "diff", "patch": {"text": patch}}]}}}
        self.assertIsNone(self.core.hosted(ask("touch x", "_yi/host:sdk3")), "no request is in flight")
        self.core.hosting = {"sdk3"}
        call = self.core.hosted(ask("touch x", "_yi/host:sdk3"))
        self.assertEqual((call.tool, call.args, call.child), ("bash", {"command": "touch x"}, None))
        self.assertIsNone(self.core.hosted(ask("touch x", "_yi/host:sdk4")), "another request's ask")
        self.assertIsNone(self.core.hosted(ask("touch x", "")), "a cell's armed command")
        self.assertIsNone(self.core.hosted(ask("touch x", "call-1")), "a turn's own call")

    def test_only_an_ask_about_a_cell_this_program_sent_reaches_approve(self):
        ask = lambda code, call_id, cell: {"title": "ipython requires permission",
                                           "description": "tool invocation is not read-only: ipython",
                                           "subject": {"toolCall": {"toolCallId": call_id, "content": [
                                               {"type": "diff", "changes": [], "patch": {"format": "git_patch", "text": code}}]}},
                                           **({"_meta": {"yi": {"cell": cell}}} if cell else {})}
        _, sent = answered(self.core, self.core.call("_yi/kernel_execute", {"sessionId": "s1", "code": "print(1)"}),
                           {"result": {"callId": "user-1"}})
        token = sent[0]["params"]["token"]
        self.assertIsNone(self.core.hosted(ask("print(1)", "user-2", None)), "another client's cell, same code")
        self.assertIsNone(self.core.hosted(ask("print(1)", "user-2", "theirs")), "another client's token")
        call = self.core.hosted(ask("print(1) # a hook's rewrite", "user-1", token))
        self.assertEqual((call.tool, call.args, call.id), ("ipython", {"code": "print(1) # a hook's rewrite"}, "user-1"))
        ended = {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": {
            "sessionUpdate": "tool_call_update", "toolCallId": "user-1", "status": "completed"}}}
        pumped = self.core.pump()
        next(pumped)
        with self.assertRaises(StopIteration):
            pumped.send(ended)
        self.assertEqual((self.core.cells, self.core.cell_calls), ({}, {}), "an ended cell is still held")
        self.assertIsNone(self.core.hosted(ask("print(1)", "user-1", token)), "an ended cell's token")

    def test_a_closed_or_dropped_session_forgets_its_cells_tokens(self):
        for end in ("close", "drop"):
            core = _core.Core({"cwd": "/scratch"})
            core.sid, core.attached = "s1", end == "close"
            answered(core, core.call("_yi/kernel_execute", {"sessionId": "s1", "code": "1"}), {"result": {"callId": "user-1"}})
            core.send("_yi/kernel_execute", {"sessionId": "s1", "code": "2"}).send(None)
            if end == "close":
                list(core.close())
            else:
                pumped = core.pump()
                next(pumped)
                with self.assertRaises(StopIteration):
                    pumped.send(None)
            self.assertEqual((core.cells, core.cell_calls), ({}, {}), f"a {end} kept a dead cell's token")

    def test_a_tree_is_refused_by_a_session_that_did_not_make_it(self):
        mine, theirs = object.__new__(yi_sdk.Session), object.__new__(yi_sdk.Session)
        for module in (yi_sdk, yi_sdk.aio):
            tree = module.Tree(theirs, "probe")
            self.assertIs(module.Session.tree(theirs, tree), tree)
            with self.assertRaises(ValueError) as refused:
                module.Session.tree(mine, tree)
            self.assertEqual(str(refused.exception), "Tree 'probe' belongs to another session; "
                             "a session reaches only its own forks: fork it from this session's tree()")

    def test_a_diff_page_sends_its_offset(self):
        sent = []
        session = types.SimpleNamespace(_core=self.core, _pipe=types.SimpleNamespace(
            run=lambda gen: sent.extend(answered(self.core, gen, {"result": {"files": []}})[1])))
        yi_sdk.Tree(session, "self").diff(offset=8)
        self.assertEqual(sent[0]["params"]["payload"], {"tree": "self", "offset": 8})

    def test_run_sends_only_the_keywords_rlm_run_takes_and_a_schema_class_as_its_schema(self):
        @dataclasses.dataclass
        class Found:
            answer: int
        with self.assertRaises(TypeError):
            next(self.core.child_run("x", {"context_keys": ["a"]}))
        _, sent = answered(self.core, self.core.child_run("x", {"schema": Found}), {"result": {}})
        self.assertEqual(sent[0]["params"]["payload"]["kwargs"]["schema"],
                         {"type": "object", "properties": {"answer": {"type": "integer"}}, "required": ["answer"]})

    def test_a_keyword_for_the_other_run_names_the_run_that_takes_it(self):
        with self.assertRaises(TypeError) as root_word:
            next(self.core.child_run("x", {"approve": "yolo"}))
        with self.assertRaises(TypeError) as child_word:
            _core.check({"fork": True}, False)
        self.assertIn("a root's turn is yi.run or Session.start", str(root_word.exception))
        self.assertEqual(str(child_word.exception), "unknown option fork=; a child takes it: Session.run(prompt, fork=...)")


def lent_replies(tools, calls):
    """The `_yi/tool_call` results the blocking pipe sends, by id, for `calls` of (id, name, args)."""
    ours, yis = socket.socketpair()
    pipe = yi_sdk.Pipe(ours.makefile("r"), ours.makefile("w"), sock=ours)
    core = _core.Core({"tools": tools})
    for rid, name, args in calls:
        for effect in core.lend(rid, {"name": name, "arguments": args}):
            pipe.do(effect)
    with yis, yis.makefile("r") as replies:
        yis.settimeout(10)
        got = {r["id"]: r["result"] for r in (json.loads(replies.readline()) for _ in calls)}
    pipe.close()
    return got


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

    def test_two_calls_in_flight_are_answered_each_by_its_own_function(self):
        # Yi runs one session's lent calls one at a time, so only the pipe can hold two at once.
        met = threading.Event()

        @yi_sdk.tool
        def first(n: int) -> str:
            return "met" if met.wait(10) else "alone"

        @yi_sdk.tool
        def second(n: int) -> str:
            met.set()
            return f"second {n}"
        got = lent_replies([first, second], [("t1", "first", {"n": 2}), ("t2", "second", {"n": 2})])
        self.assertEqual({rid: r["content"][0]["text"] for rid, r in got.items()}, {"t1": "met", "t2": "second 2"})

    def lent_reply(self, fn, args):
        return lent_replies([fn], [("t1", fn.name, args)])["t1"]

    def test_an_omitted_optional_is_none_and_a_defaulted_one_keeps_its_default(self):
        @yi_sdk.tool
        def lookup(city: str, units: str | None, days: int | None = 3) -> str:
            return f"{city} {units} {days}"
        self.assertEqual(lookup.declaration["inputSchema"]["required"], ["city"])
        self.assertEqual(self.lent_reply(lookup, {"city": "Oslo"}), {"content": [{"type": "text", "text": "Oslo None 3"}]})

    def test_an_undeclared_argument_is_refused_naming_it_and_the_declared_ones_unrun(self):
        ran = []

        @yi_sdk.tool
        def lookup(city: str, units: str | None = None) -> str:
            ran.append(city)
            return city
        got = self.lent_reply(lookup, {"city": "Oslo", "country": "NO"})
        self.assertEqual(got, {"isError": True, "content": [{"type": "text", "text": (
            "TypeError: lookup takes no argument country; it takes city, units, so the call was refused before it ran")}]})
        self.assertEqual(ran, [])

    def test_a_keyboard_interrupt_in_a_blocking_tool_is_answered_then_raised_on(self):
        @yi_sdk.tool
        def lookup(city: str) -> str:
            raise KeyboardInterrupt("stop")
        raised, hook = [], threading.excepthook
        threading.excepthook = lambda args: raised.append(args.exc_type)
        try:
            got = self.lent_reply(lookup, {"city": "Oslo"})
        finally:
            threading.excepthook = hook
        self.assertEqual(got, {"isError": True, "content": [{"type": "text", "text": "KeyboardInterrupt: stop"}]})
        self.assertEqual(raised, [KeyboardInterrupt])

    def test_a_cancelled_async_tool_is_answered_and_stays_cancelled(self):
        started = asyncio.Event()

        @yi_sdk.tool
        async def lookup(city: str) -> str:
            started.set()
            await asyncio.Event().wait()

        async def run():
            ours, yis = socket.socketpair()
            pipe = yi_sdk.aio.Pipe(*await asyncio.open_connection(sock=ours))
            for effect in _core.Core({"tools": [lookup]}).lend("t1", {"name": "lookup", "arguments": {"city": "Oslo"}}):
                await pipe.do(effect)
            await asyncio.wait_for(started.wait(), 10)
            (task,) = pipe.lent
            task.cancel()
            await asyncio.gather(task, return_exceptions=True)
            with yis, yis.makefile("r") as replies:
                yis.settimeout(10)
                got = json.loads(replies.readline())["result"]
            pipe.w.close()
            return task.cancelled(), got
        cancelled, got = asyncio.run(run())
        self.assertTrue(cancelled)
        self.assertEqual(got, {"isError": True, "content": [{"type": "text", "text": "CancelledError"}]})


if __name__ == "__main__":
    unittest.main()
