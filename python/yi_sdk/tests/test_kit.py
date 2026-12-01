"""The kit's documented example over a stub forge, and the kit's import cost: standard library only, never pulled in by `import yi_sdk`."""
import json, os, pathlib, re, subprocess, sys, types, unittest

from yi_sdk.kit import forge

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "examples"))
import kit_rows  # noqa: E402

RECORDED = json.loads((HERE.parents[2] / "scripts/fixtures/ledger/rows.json").read_text())["rows"]


def stub(pages):
    """A transport answering the n-th GET with pages[n-1], then an empty page; it records each url."""
    asked = []

    def transport(method, url, body, *, timeout):
        asked.append((method, url, timeout))
        page = int(re.search(r"page=(\d+)", url).group(1))
        return pages[page - 1] if page <= len(pages) else []
    return transport, asked


class KitRows(unittest.TestCase):
    def test_reads_every_bot_row_across_pages_and_skips_a_persons_comment(self):
        bot = [{"body": f"{r['marker']}\n{r['row']}\nbody"} for r in RECORDED[:3]]
        person = {"body": "looks good\n" + RECORDED[3]["row"].replace("<!-- ", "quoted <!-- ")}
        transport, asked = stub([bot[:2] + [person], bot[2:]])
        got = kit_rows.rows(2396, transport=transport)
        want = [(r["row"][5:].split("-meta ", 1)[0], dict(re.findall(r" ([^ =]+)=(\S*)", r["row"][:-4]))) for r in RECORDED[:3]]
        self.assertEqual(got, want)
        self.assertEqual([url for _, url, _ in asked][:2], ["repos/apex/yi/issues/2396/comments?x=1&limit=50&page=1",
                                                           "repos/apex/yi/issues/2396/comments?x=1&limit=50&page=2"])
        self.assertTrue(all(t == 30 for _, _, t in asked))

    def test_a_refused_listing_raises_and_is_never_read_as_no_rows(self):
        transport = lambda method, url, body, *, timeout: {"message": "database is locked"}
        with self.assertRaises(forge.Unanswered) as raised:
            kit_rows.rows(7, transport=transport)
        self.assertEqual(str(raised.exception), "#7's comments: database is locked")


class KitImport(unittest.TestCase):
    def test_a_shallow_install_imports_and_says_why_its_selfchecks_cannot_run(self):
        # `pip install --target /opt/app` puts the kit at /opt/app/yi_sdk/kit, five directories from the root.
        kit = pathlib.Path(forge.__file__).parent
        for name in ("forge", "gitrun", "ledger"):
            module = types.ModuleType(name)
            module.__file__ = f"/opt/app/yi_sdk/kit/{name}.py"
            exec(compile((kit / f"{name}.py").read_text(), module.__file__, "exec"), module.__dict__)
            needs = {"forge": "graph", "ledger": "recorded"}.get(name)
            if needs:
                with self.assertRaises(SystemExit) as said:
                    getattr(module, needs)()
                self.assertIn("in a Yi checkout above /opt/app/yi_sdk/kit", str(said.exception))

    def run_python(self, code):
        env = {**os.environ, "PYTHONPATH": str(HERE.parent / "src")}
        return subprocess.run([sys.executable, "-c", code], capture_output=True, text=True, env=env, timeout=60, check=True).stdout

    def test_import_yi_sdk_leaves_the_kit_unloaded(self):
        self.assertEqual(self.run_python("import sys, yi_sdk; print(sorted(m for m in sys.modules if m.startswith('yi_sdk.kit')))"), "[]\n")

    def test_the_kit_imports_the_standard_library_only(self):
        code = ("import os, sys, sysconfig; before = set(sys.modules); from yi_sdk.kit import forge, gitrun, ledger; "
                "homes = tuple(os.path.realpath(p) for p in (sysconfig.get_path('stdlib'), sysconfig.get_path('platstdlib'), sys.modules['yi_sdk'].__path__[0])); "
                "print(sorted(m for m in set(sys.modules) - before if not os.path.realpath(getattr(sys.modules[m], '__file__', None) or homes[0]).startswith(homes)))")
        self.assertEqual(self.run_python(code), "[]\n")


if __name__ == "__main__":
    unittest.main()
