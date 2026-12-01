from __future__ import annotations

import asyncio
import base64
import unittest

import rlm
from yi import browser

AX_TREE = {"nodes": [
    {"nodeId": "1", "role": {"value": "RootWebArea"}, "name": {"value": "form"}, "childIds": ["2"],
     "backendDOMNodeId": 2000000000},
    {"nodeId": "2", "parentId": "1", "role": {"value": "generic"}, "childIds": ["3", "4"],
     "backendDOMNodeId": 2000000002},
    {"nodeId": "3", "parentId": "2", "role": {"value": "textbox"}, "childIds": [],
     "backendDOMNodeId": 2000000003},
    {"nodeId": "4", "parentId": "2", "role": {"value": "button"}, "name": {"value": "Go"},
     "childIds": [], "backendDOMNodeId": 2000000004},
]}


class Browser(unittest.TestCase):
    """The shapes Moli 1.1.28 answered in target/moli/lever2.py: the AX tree above is its
    ``Accessibility.getFullAXTree`` for a one-input, one-button form, trimmed of properties."""

    def setUp(self) -> None:
        self.real = rlm.host_request
        self.sent: list[tuple[str, dict]] = []

        async def request(kind: str, payload: dict | None = None) -> dict:
            payload = payload or {}
            self.sent.append((kind, payload))
            if kind == "browser.open":
                return {"page": 7, "engine": "moli"}
            if kind == "browser.read":
                return {"text": "<<<yi-external 0 source=\"http://x/\" trust=\"untrusted\">>>\nhi"}
            if kind == "browser.events":
                return {"events": [{"kind": "page_error", "message": "uncaught: boom"},
                                   {"kind": "url", "url": "http://x/"}], "dropped": 3, "cap": 200}
            method = payload.get("method")
            answers = {
                "Accessibility.getFullAXTree": AX_TREE,
                "DOM.resolveNode": {"object": {"objectId": "obj-4"}},
                "Runtime.callFunctionOn": {"result": {"value": [40.5, 12.0]}},
                "Runtime.evaluate": {"result": {"value": True}},
                "Page.captureScreenshot": {"data": base64.b64encode(b"\x89PNG").decode()},
                "Page.getLayoutMetrics": {"cssLayoutViewport": {"clientWidth": 1600, "clientHeight": 1000}},
            }
            return {"result": answers.get(method, {})}

        rlm.host_request = request

    def tearDown(self) -> None:
        rlm.host_request = self.real

    def run_(self, coro):
        return asyncio.run(coro)

    def cdp_calls(self) -> list[tuple[str, dict]]:
        return [(p["method"], p["params"]) for k, p in self.sent if k == "browser.cdp"]

    def test_open_sends_every_lever_it_was_given_and_only_those(self) -> None:
        """Dies with a lever the model set (engine flags, scale) silently dropped on the way."""
        self.run_(browser.open("http://x/", width=1280, height=800, scale=2,
                               flags=["--block-private-networks"]))
        kind, payload = self.sent[0]
        self.assertEqual(kind, "browser.open")
        self.assertEqual(payload, {"url": "http://x/", "width": 1280, "height": 800, "scale": 2,
                                   "flags": ["--block-private-networks"]})

    def test_a_tree_ref_clicks_the_node_it_named(self) -> None:
        """Dies with ``@e`` refs counted over hidden wrappers, so a click lands on a neighbour."""
        page = browser.Page(7, "moli")
        lines = self.run_(page.tree()).splitlines()
        self.assertEqual(lines, ["- RootWebArea: form [@e1]", "  - textbox [@e2]", "  - button: Go [@e3]"])
        self.run_(page.click("@e3"))
        calls = self.cdp_calls()
        resolved = [p for m, p in calls if m == "DOM.resolveNode"]
        self.assertEqual(resolved, [{"backendNodeId": 2000000004}])
        presses = [p for m, p in calls if m == "Input.dispatchMouseEvent"]
        self.assertEqual([(p["type"], p["x"], p["y"]) for p in presses],
                         [("mousePressed", 40.5, 12.0), ("mouseReleased", 40.5, 12.0)])

    def test_two_shown_nodes_never_share_a_ref_when_one_has_no_dom_node(self) -> None:
        """Dies with a node lacking a DOM id printing the next node's ref, so a click on that
        ref lands on the other node."""
        tree = {"nodes": [dict(n) for n in AX_TREE["nodes"]]}
        del tree["nodes"][2]["backendDOMNodeId"]
        real = rlm.host_request

        async def request(kind: str, payload: dict | None = None) -> dict:
            if (payload or {}).get("method") == "Accessibility.getFullAXTree":
                return {"result": tree}
            return await real(kind, payload)

        rlm.host_request = request
        page = browser.Page(7, "moli")
        refs = [line.rsplit("[", 1)[1] for line in self.run_(page.tree()).splitlines()]
        self.assertEqual(refs, ["@e1]", "@e2]", "@e3]"])
        self.assertNotIn("@e2", page._refs)
        self.assertEqual(page._refs["@e3"], 2000000004)

    def test_read_returns_the_hosts_fenced_text_not_the_raw_page(self) -> None:
        """Dies with a page's own words reaching the model unfenced, as instructions."""
        said = self.run_(browser.Page(7, "moli").read())
        self.assertTrue(said.startswith("<<<yi-external"), said)
        self.assertEqual(self.sent[-1], ("browser.read", {"page": 7}))

    def test_a_shot_width_scales_the_viewport_clip_to_that_many_pixels(self) -> None:
        """Dies with ``width`` ignored: the model asked for 800 across and got the 1600 page."""
        page = browser.Page(7, "moli")
        data = self.run_(page.shot(width=800, format="jpeg", quality=60))
        self.assertEqual(data, b"\x89PNG")
        (_, params), = [c for c in self.cdp_calls() if c[0] == "Page.captureScreenshot"]
        self.assertEqual(params, {"format": "jpeg", "quality": 60,
                                  "clip": {"x": 0, "y": 0, "width": 1600, "height": 1000, "scale": 0.5}})

    def test_events_name_the_cap_that_dropped_some_and_errors_keep_only_script_errors(self) -> None:
        """Dies with dropped events silent, or a url change reported as a script error."""
        page = browser.Page(7, "moli")
        found = self.run_(page.events())
        self.assertEqual(found[0], {"kind": "dropped", "count": 3, "cap": 200})
        self.assertEqual(self.run_(page.errors()), ["uncaught: boom"])

    def test_any_cdp_method_passes_through_with_its_params(self) -> None:
        """Dies with a lever the shortcuts do not cover unreachable."""
        page = browser.Page(7, "moli")
        self.run_(page.cdp("Emulation.setEmulatedMedia", media="print", timeout_ms=500))
        self.assertEqual(self.sent[-1], ("browser.cdp", {"page": 7, "method": "Emulation.setEmulatedMedia",
                                                         "params": {"media": "print"}, "timeout_ms": 500}))


if __name__ == "__main__":
    unittest.main()
