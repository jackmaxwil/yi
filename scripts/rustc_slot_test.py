#!/usr/bin/env python3
"""Prove rustc_slot.pl runs no more compilers at once than it has slots, frees a killed one's, and never fails a compile."""
import os
import pathlib
import subprocess
import tempfile
import time
import unittest

SLOT = str(pathlib.Path(__file__).resolve().parent / "rustc_slot.pl")


class Slots(unittest.TestCase):
    def setUp(self):
        self.dir = tempfile.TemporaryDirectory()
        self.addCleanup(self.dir.cleanup)
        self.env = {**os.environ, "RUSTC_SLOT_DIR": self.dir.name + "/slots", "RUSTC_SLOTS": "2"}

    def start(self, *command, **env):
        return subprocess.Popen([SLOT, *command], env={**self.env, **env})

    def test_no_more_run_at_once_than_there_are_slots(self):
        log = pathlib.Path(self.dir.name, "log")
        for run in [self.start("sh", "-c", f'echo + >> "{log}"; sleep 0.2; echo - >> "{log}"') for _ in range(8)]:
            self.assertEqual(run.wait(30), 0)
        running, most = 0, 0
        for mark in log.read_text().split():
            running += 1 if mark == "+" else -1
            most = max(most, running)
        self.assertEqual((running, most), (0, 2))

    def test_a_daemon_the_command_leaves_holds_no_slot(self):
        # The sccache server outlives the compile that started it.
        for _ in range(3):
            self.assertEqual(self.start("sh", "-c", "sleep 20 >/dev/null 2>&1 &", RUSTC_SLOTS="1").wait(10), 0)

    def test_a_killed_run_frees_its_slot(self):
        held = self.start("sleep", "20", RUSTC_SLOTS="1")
        time.sleep(0.3)
        held.kill()
        held.wait(10)
        self.assertEqual(self.start("true", RUSTC_SLOTS="1").wait(10), 0)

    def test_the_exit_is_the_commands_and_no_slot_folder_is_no_failure(self):
        self.assertEqual(self.start("sh", "-c", "exit 7").wait(10), 7)
        self.assertEqual(self.start("sh", "-c", "exit 3", RUSTC_SLOT_DIR="/dev/null/none").wait(10), 3)


if __name__ == "__main__":
    unittest.main()
