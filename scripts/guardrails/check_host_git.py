#!/usr/bin/env python3
"""The host's git has one door. Incident: four runners differed in environment, and one honoured a
child's hooks. Anything else spawning git in production source fails here; process.rs holds the door."""
import re, sys, pathlib, tempfile
sys.path.insert(0, str(pathlib.Path(__file__).parent))
from _common import ROOT, src_files, prod_lines, fail

SPAWN = re.compile(r'\b(?:keyless_)?command\(\s*"git"\s*\)')
# A git the door gives out runs whatever it is told, so it is asked for by these alone, as often as
# this: any other goes through runtime's lane/hostgit.rs, which refuses to write shared settings.
GIVEN = re.compile(
    r'(?<!fn )\b(?:host_command\(\s*"git"|host_git\(|person_git\(|command\(\s*"[^"]*/git"'
    r'|Command::new\(\s*"(?:[^"]*/)?git")'
)
ASKED = {
    "crates/cli/src/host.rs": 1,
    "crates/cli/src/shells.rs": 2,
    "crates/runtime/src/commit/ask.rs": 1,
    "crates/runtime/src/commit/make.rs": 1,
    "crates/runtime/src/lane/hostgit.rs": 3,
    "crates/runtime/src/lane/hostgit/writes.rs": 1,
    "crates/runtime/src/plan/why.rs": 1,
    "crates/runtime/src/provider/codex.rs": 1,
    "crates/runtime/src/workspace.rs": 1,
    "crates/tools/src/checkpoint.rs": 7,
    "crates/tools/src/orient.rs": 1,
}
DOOR = "crates/tools/src/process.rs"


def offenders(files, root, asked=ASKED):
    errs, left = [], dict(asked)
    for f in files:
        name = f.relative_to(root).as_posix()
        if name == DOOR:
            continue
        for i, line in enumerate(prod_lines(f), 1):
            if SPAWN.search(line):
                errs.append(f"{name}:{i}: spawn git through yi_tools::host_command: {line.strip()}")
        text = "\n".join(prod_lines(f))
        given, known = len(GIVEN.findall(text)), left.pop(name, 0)
        if given != known:
            errs.append(f"{name}: asks for a git {given} times, {known} known here: run it by "
                        "lane::hostgit, or see that it writes no shared settings and count it")
    return errs + [f"{name}: is gone, and still counted here" for name in left]


def selfcheck():
    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp)
        src = root / "crates/x/src"
        src.mkdir(parents=True)
        (root / "crates/tools/src").mkdir(parents=True)
        cases = {
            src / "bad.rs": 'fn a() { let c = yi_tools::command("git"); }\n',
            src / "keyless.rs": 'fn a() { let c = keyless_command("git"); }\n',
            src / "fine.rs": 'fn a() { let c = command("uv"); }\n',
            src / "a.rs": 'fn a() { host_command(\n    "git",\n    cwd,\n); }\n',
            src / "b.rs": 'fn a() { crate::hostgit::host_git(cwd); }\n',
            src / "c.rs": 'fn a() { yi_tools::person_git(top); }\n',
            src / "d.rs": 'fn a() { command("/usr/bin/git"); }\n',
            src / "e.rs": 'fn a() { Command::new("git"); }\n',
            src / "more.rs": 'fn a() { host_git(a); host_git(b); }\n',
            src / "known.rs": 'fn a() { host_git(a); host_command("ssh", b); }\n',
            src / "says.rs": 'fn host_git(cwd: &Path) {}\n',
            src / "test_only.rs": '#[cfg(test)]\nmod tests {\n    fn a() { command("git"); }\n}\n',
            root / DOOR: 'fn a() { command("git"); }\n',
        }
        for path, text in cases.items():
            path.write_text(text)
        asked = {f"crates/x/src/{name}.rs": 1 for name in ("more", "known", "gone")}
        got = sorted(pathlib.Path(err.split(":")[0]).stem for err in offenders(cases, root, asked))
        want = ["a", "b", "bad", "c", "d", "e", "gone", "keyless", "more"]
        fail([] if got == want else [f"selfcheck: {got} != {want}"], "host_git --selfcheck")


if "--selfcheck" in sys.argv:
    selfcheck()
else:
    fail(offenders(src_files(), ROOT), "host_git")
