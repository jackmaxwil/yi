"""`yi.bang.system`: what a `!cmd` line prints and leaves behind, against a real `/bin/sh`."""
from __future__ import annotations

import contextlib
import io
import subprocess
import unittest
from unittest import mock

import rlm
from yi import bang


class Shell:
    def __init__(self, raise_on_error: bool = False) -> None:
        self.user_ns: dict = {"name": "world"}
        self.system_raise_on_error = raise_on_error

    def var_expand(self, cmd: str, depth: int = 0) -> str:
        return cmd.replace("$name", self.user_ns["name"])


def run(cmd: str, shell: Shell) -> str:
    out = io.StringIO()
    with mock.patch.object(rlm, "get_ipython", lambda: shell), contextlib.redirect_stdout(out):
        bang.system(cmd)
    return out.getvalue()


class Bang(unittest.TestCase):
    def test_stdout_and_stderr_arrive_in_the_order_written_with_names_expanded(self) -> None:
        shell = Shell()
        printed = run("echo one; echo two >&2; echo $name", shell)
        self.assertEqual(printed, "one\ntwo\nworld\n")
        self.assertEqual(shell.user_ns["_exit_code"], 0)

    def test_a_failing_command_records_its_exit_code(self) -> None:
        shell = Shell()
        run("exit 3", shell)
        self.assertEqual(shell.user_ns["_exit_code"], 3)

    def test_raise_on_error_raises_with_the_exit_code(self) -> None:
        with self.assertRaises(subprocess.CalledProcessError) as raised:
            run("exit 4", Shell(raise_on_error=True))
        self.assertEqual(raised.exception.returncode, 4)

    def test_a_command_reading_stdin_sees_end_of_input(self) -> None:
        self.assertEqual(run("cat; echo done", Shell()), "done\n")


if __name__ == "__main__":
    unittest.main()
