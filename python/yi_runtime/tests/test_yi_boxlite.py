from __future__ import annotations

import asyncio
import json
import pathlib
import shutil
import subprocess
import unittest

import rlm
from yi import boxlite, place

VERBS = json.loads((pathlib.Path(__file__).parent / "vectors" / "boxlite_verbs.json").read_text())["verbs"]


class Broker(unittest.TestCase):
    """The host's ``place.*`` replies, shaped as crates/runtime/src/place.rs answers them."""

    def setUp(self) -> None:
        self.real = rlm.host_request
        self.sent: list[tuple[str, dict]] = []
        self.replies: dict[str, dict] = {}
        self.refuse: dict[str, str] = {}

        async def request(kind: str, payload: dict | None = None) -> dict:
            self.sent.append((kind, payload or {}))
            if kind in self.refuse:
                raise RuntimeError(self.refuse[kind])
            return self.replies.get(kind, {"output": "", "exit_code": 0, "timed_out": False})

        rlm.host_request = request

    def tearDown(self) -> None:
        rlm.host_request = self.real

    def go(self, coro):
        return asyncio.run(coro)

    def test_run_sends_a_typed_spec_and_returns_the_address(self) -> None:
        self.replies["place.up"] = {"name": "lab", "image": "alpine",
                                    "ports": [{"host": 18080, "guest": 80, "address": "127.0.0.1:18080"}]}
        box = self.go(boxlite.run("alpine", name="lab", ports={0: 80}, allow_net=["a.com"], lane=True))
        kind, payload = self.sent[0]
        self.assertEqual(kind, "place.up")
        self.assertEqual(payload["ports"], [[0, 80]])
        self.assertEqual(payload["allow_net"], ["a.com"])
        self.assertTrue(payload["lane"])
        self.assertNotIn("network", payload)
        self.assertEqual(box.address, "127.0.0.1:18080")
        self.assertEqual(box.address_of(80), "127.0.0.1:18080")
        self.assertIsNone(box.address_of(81))

    def test_no_network_is_sent_as_false(self) -> None:
        self.replies["place.up"] = {"name": "n", "image": "alpine", "ports": []}
        self.go(boxlite.run("alpine", name="n", network=False))
        self.assertIs(self.sent[0][1]["network"], False)

    def test_a_refusal_from_the_host_is_a_boxlite_error_with_its_words(self) -> None:
        self.refuse["place.up"] = "place: box lab needs a person's yes (it can reach the whole internet from inside)"
        with self.assertRaises(boxlite.BoxliteError) as ctx:
            self.go(boxlite.run("alpine", name="lab"))
        self.assertIn("needs a person's yes", str(ctx.exception))

    def test_exec_sends_argv_whole_and_reports_the_exit(self) -> None:
        self.replies["place.exec"] = {"output": "boom\n", "exit_code": 3, "timed_out": False}
        box = boxlite.Box("lab", "alpine", [])
        result = self.go(box.exec("echo", "a; touch pwned", env={"K": "v w"}, workdir="/root"))
        self.assertEqual(self.sent[0][1]["argv"], ["echo", "a; touch pwned"])
        self.assertEqual(self.sent[0][1]["env"], {"K": "v w"})
        self.assertFalse(result.ok)
        self.assertEqual(result.exit_code, 3)
        with self.assertRaises(boxlite.BoxliteError):
            self.go(box.exec("false", check=True))

    def test_a_timed_out_command_is_not_ok_even_with_exit_zero(self) -> None:
        self.replies["place.exec"] = {"output": "", "exit_code": 0, "timed_out": True}
        self.assertFalse(self.go(boxlite.Box("lab", "alpine", []).exec("sleep", "9")).ok)

    def test_sh_wraps_one_script_in_sh_dash_c(self) -> None:
        self.go(boxlite.Box("lab", "alpine", []).sh("echo $HOME"))
        self.assertEqual(self.sent[0][1]["argv"], ["sh", "-c", "echo $HOME"])

    def test_write_and_read_go_through_put_and_get(self) -> None:
        self.replies["place.get"] = {"content": "hi", "cut": "[kept 1 of 9 bytes (MAX_FILE 1)]"}
        box = boxlite.Box("lab", "alpine", [])
        self.go(box.write("/tmp/x.txt", "hi"))
        self.assertEqual(self.sent[0], ("place.put", {"box": "lab", "path": "/tmp/x.txt", "content": "hi"}))
        self.assertEqual(self.go(box.read("/tmp/x.txt")), "hi")
        self.assertIn("MAX_FILE", box.read_cut)

    def test_network_logs_inspect_top_kill_and_down_name_their_verbs(self) -> None:
        box = boxlite.Box("lab", "alpine", [])
        self.go(box.network("enabled", ["a.com"]))
        self.go(box.logs(5))
        self.go(box.inspect())
        self.go(box.top())
        self.go(box.kill("ab12"))
        self.go(box.signal("ab12", 15))
        self.go(box.down())
        self.assertEqual([kind for kind, _ in self.sent],
                         ["place.net", "place.logs", "place.inspect", "place.top", "place.kill", "place.signal", "place.down"])
        self.assertEqual(self.sent[0][1], {"box": "lab", "outbound": "enabled", "allow_net": ["a.com"]})

    def test_get_finds_a_box_the_session_holds_and_names_the_miss(self) -> None:
        self.replies["place.list"] = {"boxes": [{"name": "lab", "image": "alpine", "ports": []}], "cap": 4}
        self.assertEqual(self.go(boxlite.get("lab")).name, "lab")
        with self.assertRaises(boxlite.BoxliteError):
            self.go(boxlite.get("nope"))


class Address(unittest.TestCase):
    def test_an_address_splits_into_host_runtime_and_the_whole_image(self) -> None:
        got = place.parse("run://build1/boxlite/ghcr.io/o/kali:2026@sha256:ab")
        self.assertEqual(tuple(got), ("build1", "boxlite", "ghcr.io/o/kali:2026@sha256:ab"))

    def test_a_malformed_address_names_the_form(self) -> None:
        for bad in ("alpine", "run://", "run://local", "run://local/boxlite/", "run:///boxlite/a",
                    "run://a b/boxlite/x", "run://local/vm/x", "run://local/boxlite/--privileged"):
            with self.assertRaises(ValueError, msg=bad):
                place.parse(bad)

    def test_open_sends_on_for_a_remote_host_and_not_for_local(self) -> None:
        sent = []
        real = rlm.host_request

        async def request(kind, payload=None):
            sent.append((kind, payload))
            return {"name": "n", "image": "alpine", "ports": []}

        rlm.host_request = request
        try:
            asyncio.run(place.open("run://build1/boxlite/alpine", name="n", network=False))
            asyncio.run(place.open("run://local/boxlite/alpine", name="n", network=False))
        finally:
            rlm.host_request = real
        self.assertEqual(sent[0][1]["on"], "build1")
        self.assertNotIn("on", sent[1][1])

    def test_a_docker_address_is_refused_in_a_cell_with_the_child_spelling(self) -> None:
        with self.assertRaises(ValueError) as ctx:
            asyncio.run(place.open("run://local/docker/alpine"))
        self.assertIn("isolation='container:alpine'", str(ctx.exception))


class Coverage(unittest.TestCase):
    """A BoxLite command with neither a wrapper nor a reason is a gap the next release would hide."""

    def test_every_command_of_0_16_2_is_covered_or_excluded_with_a_reason(self) -> None:
        unaccounted = [v for v in VERBS if v not in boxlite.COVERED and v not in boxlite.EXCLUDED]
        self.assertEqual(unaccounted, [], f"add each to COVERED (with its wrapper) or EXCLUDED (with why): {unaccounted}")

    def test_nothing_is_both_covered_and_excluded_and_no_entry_is_stale(self) -> None:
        self.assertEqual(set(boxlite.COVERED) & set(boxlite.EXCLUDED), set())
        known = set(VERBS) | {"mount"}
        self.assertEqual([v for v in {**boxlite.COVERED, **boxlite.EXCLUDED} if v not in known], [])
        self.assertTrue(all(reason.strip() for reason in boxlite.EXCLUDED.values()))

    def test_the_installed_boxlite_has_no_command_this_table_does_not_know(self) -> None:
        program = shutil.which("boxlite")
        if not program:
            self.skipTest("no boxlite on PATH; the installed command list was not compared")
        out = subprocess.run([program, "--help"], capture_output=True, text=True, timeout=30).stdout
        listed = out.split("Commands:")[1].split("Options:")[0].split("\n")
        seen = [line.split()[0] for line in listed if line.startswith("  ") and line.split()]
        unknown = [v for v in seen if v not in boxlite.COVERED and v not in boxlite.EXCLUDED]
        self.assertEqual(unknown, [], f"this boxlite has commands yi.boxlite does not account for: {unknown}")


if __name__ == "__main__":
    unittest.main()
