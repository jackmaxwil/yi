"""The design's use cases against the real binary on the stand-in model, and every example file run
as a program. Not picked up by `unittest discover` (no `test` prefix): it needs a built `yi`, so
crates/cli/tests/python_sdk.rs runs it with YI_BIN pointing at the binary cargo built."""
import asyncio, dataclasses, os, pathlib, subprocess, sys, unittest

import yi_sdk as yi
from scratch import BIN, Live, children

EXAMPLES = pathlib.Path(__file__).resolve().parents[1] / "examples"
WRITE = {"tool": "write", "args": {"path": "note.txt", "content": "tidy\n"}}


@dataclasses.dataclass
class Risk:
    file: str
    line: int


class UseCases(Live):
    def test_1_one_question_one_answer(self):
        a = self.yi.ask("What does this repository do?", here=True)
        self.assertEqual((str(a), a.final, a.cost), ("faux: ", "stop", 0.0))
        self.assertTrue(a.session)

    def test_4_a_streamed_turn_matches_typed_events(self):
        seen = []
        with yi.testing.faux(replies=[WRITE, "wrote the note"]) as model:
            turn = self.yi.run("Tidy the note.", model=model, here=True, approve="yolo")
            for event in turn:
                match event:
                    case yi.Text(delta=d):
                        seen.append(("text", d))
                    case yi.ToolStart(name=n, args=a):
                        seen.append(("tool", n, a["path"]))
                    case yi.ToolEnd(name=n, is_error=e):
                        seen.append(("end", n, e))
            a = turn.result()
        self.assertEqual(seen, [("tool", "write", "note.txt"), ("end", "write", False), ("text", "wrote the note")])
        self.assertEqual((a.final, (self.repo / "note.txt").read_text()), ("stop", "tidy\n"))

    def test_5_a_conversation_keeps_one_session(self):
        with yi.testing.faux(replies=["Read it.", "Added it."]) as model:
            with self.yi.session(model=model, here=True) as s:
                first, second = s.prompt("Read the auth module."), s.prompt("Now add rate limiting.")
        self.assertEqual(children(), [], "the with block left its yi acp child alive")
        self.assertEqual((first.text, second.text), ("Read it.", "Added it."))
        self.assertEqual(first.session, second.session)
        self.assertEqual(first.session, s.id)

    def test_6_a_second_process_resumes_by_id_and_by_last(self):
        a = self.yi.ask("Plan the migration.", here=True)
        with yi.testing.faux(replies=["Step one done."]) as model:
            with self.yi.session(a.session, model=model, here=True) as s:
                b = s.prompt("Go ahead with step 1.")
        with yi.testing.faux(replies=["Step two done."]) as model:
            with self.yi.session(last=True, model=model, here=True) as s:
                c = s.prompt("And step 2.")
        self.assertEqual((b.text, b.session, c.text, c.session), ("Step one done.", a.session, "Step two done.", a.session))
        with self.assertRaises(yi.Failed):
            self.yi.session("01a00000-0000-7000-8000-000000000000", here=True)

    def test_7_with_no_callback_an_ask_is_refused_and_listed(self):
        with yi.testing.faux(replies=[WRITE, "could not write"]) as model:
            a = self.yi.ask("Tidy the note.", model=model, here=True, approve="ask")
        self.assertEqual((a.final, bool(a)), ("denied", False))
        self.assertEqual([(d.call.tool, d.call.args["path"]) for d in a.denied], [("write", "note.txt")])
        self.assertFalse((self.repo / "note.txt").exists())

    def test_7_a_callback_that_allows_runs_the_call(self):
        calls = []
        with yi.testing.faux(replies=[WRITE, "wrote the note"]) as model:
            a = self.yi.ask("Tidy the note.", model=model, here=True,
                            approve=lambda call: calls.append(call.tool) or yi.ALLOW)
        self.assertEqual((calls, a.final, a.denied), (["write"], "stop", ()))
        self.assertEqual((self.repo / "note.txt").read_text(), "tidy\n")

    def test_7_a_callback_that_denies_refuses_the_call(self):
        with yi.testing.faux(replies=[WRITE, "could not write"]) as model:
            a = self.yi.ask("Tidy the note.", model=model, here=True, approve=lambda call: False)
        self.assertEqual((a.final, a.denied[0].reason), ("denied", "the approve callback refused it"))
        self.assertFalse((self.repo / "note.txt").exists())

    def test_15_on_ask_answers_the_question_and_the_turn_goes_on(self):
        question = {"question": "Which driver?", "options": [{"label": "postgres"}, {"label": "sqlite"}]}
        with yi.testing.faux(replies=[{"tool": "ask_user", "args": question}, "Using postgres."]) as model:
            a = self.yi.ask("Upgrade the database driver.", model=model, here=True,
                            on_ask=lambda ask: ask.options[0])
        self.assertEqual((a.final, a.text), ("stop", "Using postgres."))
        with yi.testing.faux(replies=[{"tool": "ask_user", "args": question}]) as model:
            b = self.yi.ask("Upgrade the database driver.", model=model, here=True)
        self.assertEqual((b.final, b.asked[0].options), ("asked", ("postgres", "sqlite")))

    def test_18_faux_answers_from_its_script_with_no_spend(self):
        with yi.testing.faux(replies=["LGTM"]) as model:
            a = yi.ask("Review.", model=model, home=self.home, bin=BIN)
        self.assertEqual((a.text, a.cost, a.final), ("LGTM", 0, "stop"))
        self.assertTrue(list((self.home / ".yi" / "sessions").glob(f"*/*{a.session}.jsonl")), "home= was not used")

    def test_2_a_typed_answer_over_acp(self):
        with yi.testing.faux(replies=['[{"file": "a.rs", "line": 3}]', "three"]) as model:
            with self.yi.session(model=model, here=True, schema=list[Risk]) as s:
                good, bad = s.prompt("List risks."), s.prompt("Again.")
        self.assertEqual((good.final, good.value), ("stop", [Risk("a.rs", 3)]))
        self.assertEqual((bad.final, bad.value, bad.text), ("error", None, "three"))

    def test_the_async_twin_runs_the_same_turns(self):
        async def main():
            async def allow(call):
                return yi.ALLOW
            with yi.testing.faux(replies=[WRITE, "wrote the note"]) as model:
                a = await yi.aio.ask("Tidy.", model=model, here=True, approve=allow, home=self.home, bin=BIN)
            async with yi.aio.session(here=True, home=self.home, bin=BIN) as s:
                turn = await s.start("Hello")
                text = [d async for d in turn.text]
                b = await turn.result()
            return a, text, b
        a, text, b = asyncio.run(main())
        self.assertEqual((a.final, (self.repo / "note.txt").exists()), ("stop", True))
        self.assertEqual((text, b.text, b.final), (["faux: "], "faux: ", "stop"))

    def test_a_word_whose_door_is_missing_raises_not_yet_naming_it(self):
        with self.assertRaises(yi.NotYet) as raised:
            self.yi.ask("Where is order 1182?", tools=[print], here=True)
        self.assertIn("_yi/tool_call", str(raised.exception))
        with self.assertRaises(TypeError):
            self.yi.ask("x", here=True, modle="typo")
        with self.yi.session(here=True) as s, self.assertRaises(yi.NotYet) as raised:
            s.queue("after this")
        self.assertIn("apex/yi#2444", str(raised.exception))

    def test_a_cancelled_turn_ends_cancelled_not_error(self):
        with yi.testing.faux(replies=[{"tool": "bash", "args": {"command": "sleep 20"}}, "done"]) as model:
            with self.yi.session(model=model, here=True, approve="yolo") as s:
                turn = s.start("Run the slow job.")
                for event in turn:
                    if isinstance(event, yi.ToolStart):
                        turn.cancel()
                a = turn.result()
        self.assertEqual((a.final, bool(a)), ("cancelled", False))


class Examples(Live):
    """Every documented example is run as a program, so none can rot."""

    def run_example(self, name):
        env = {**os.environ, "HOME": str(self.home), "YI_BIN": BIN,
               "PYTHONPATH": os.pathsep.join(sys.path)}
        done = subprocess.run([sys.executable, str(EXAMPLES / name)], cwd=self.repo, env=env,
                              capture_output=True, text=True, timeout=50)
        self.assertEqual(done.returncode, 0, done.stderr)
        return done.stdout

    def test_every_example_file_runs(self):
        expected = {"ask.py": "faux: \n", "conversation.py": "\n", "resume.py": "True\n",
                    "approve.py": "faux: \n", "typed.py": "src/parse.rs 88 unchecked index\n",
                    "person.py": "Using postgres.\n", "faux_test.py": "ok\n", "stream.py": "faux: \n",
                    "aio_ask.py": "faux: \nfaux: \nstop\n"}
        self.assertEqual(sorted(expected), sorted(p.name for p in EXAMPLES.glob("*.py")))
        for name, out in expected.items():
            with self.subTest(name):
                self.assertEqual(self.run_example(name), out)


class Hello(Live):
    """The cheap one `just check` runs: hello world as a program, on the built binary."""

    def test_hello_world_prints_the_answer(self):
        self.assertEqual(Examples.run_example(self, "ask.py"), "faux: \n")


if __name__ == "__main__":
    unittest.main()
