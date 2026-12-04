"""The check word against the real binary on the stand-in model: a prompt's check commands rerun
until green, at the cap, unstartable, and cancelled mid-check. Run by crates/cli/tests/python_sdk.rs
with YI_BIN pointing at the binary cargo built, in a lane of its own beside live_sdk."""
import asyncio, subprocess, time

import yi_sdk as yi
from scratch import BIN, Live


class Checks(Live):
    def test_a_check_red_once_reprompts_once_and_the_answer_says_green(self):
        fixes = ["It is done.", {"tool": "bash", "args": {"command": "touch done.txt"}}, "Now it is."]
        with yi.testing.faux(replies=fixes) as model:
            a = self.yi.ask("Make the failing test pass.", check="test -f done.txt", model=model, here=True)
        self.assertEqual((a.final, a.text, a.check.kind, a.check.reds, a.check.reprompts, a.check.cap),
                         ("stop", "Now it is.", "green", 1, 1, 3))
        self.assertTrue(a)

    def test_a_check_that_never_passes_ends_at_the_cap_in_the_async_twin(self):
        async def main(passes_at):
            log = self.repo / f"runs-{passes_at}.log"
            gate = [f"echo run >> {log}", f"test $(wc -l < {log}) -ge {passes_at}"]
            with yi.testing.faux(replies=["a", "b", "c", "d", "e"]) as model:
                async with yi.aio.Yi(home=self.home, bin=BIN).session(model=model, here=True) as s:
                    a = await s.prompt("Make the gate pass.", check=[" && ".join(gate)])
            return a.final, a.check.kind, a.check.reds, a.check.reprompts, len(log.read_text().splitlines())
        self.assertEqual(asyncio.run(main(5)), ("check_red", "cap", 4, 3, 4))

    def test_a_check_that_cannot_start_raises_before_any_model_call(self):
        with yi.testing.faux(replies=[{"tool": "bash", "args": {"command": "touch ran.txt"}}, "ran"]) as model:
            with self.assertRaises(yi.Failed) as raised:
                self.yi.ask("Make it pass.", check="jsut check", model=model, here=True)
        self.assertIn("`jsut` is not runnable", str(raised.exception))
        self.assertFalse((self.repo / "ran.txt").exists())

    def test_a_cancel_mid_check_ends_the_turn_and_leaves_no_process(self):
        pids = self.repo / "pids"
        gate = f"sleep 300 & echo $! >> {pids}; echo $$ >> {pids}; sleep 300"
        with yi.testing.faux(replies=["done"]) as model, self.yi.session(model=model, here=True) as s:
            turn = s.start("Make it pass.", check=gate)
            while not pids.exists() or len(pids.read_text().split()) < 2:
                time.sleep(0.05)
            turn.cancel()
            a = turn.result(timeout=60)
        self.assertEqual((a.final, a.check.kind), ("cancelled", "ended"))
        for pid in pids.read_text().split():
            ends = time.monotonic() + 10
            while subprocess.run(["kill", "-0", pid], capture_output=True).returncode == 0:
                self.assertLess(time.monotonic(), ends, f"pid {pid} outlived the cancel")
                time.sleep(0.05)

    def test_a_cancel_during_the_checked_run_leaves_the_session_ready(self):
        started = self.repo / "started"
        bash = {"tool": "bash", "args": {"command": f"touch {started}; sleep 5"}}
        with yi.testing.faux(replies=[bash, "after"]) as model, \
                self.yi.session(model=model, here=True, approve="yolo") as s:
            turn = s.start("Make it pass.", check="true")
            while not started.exists():
                time.sleep(0.05)
            turn.cancel()
            a = turn.result(timeout=60)
            b = s.prompt("next", timeout=60)
        self.assertEqual((a.final, a.check.kind, b.final, b.text), ("cancelled", "ended", "stop", "after"))
