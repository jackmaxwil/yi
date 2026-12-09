#!/usr/bin/env python3
"""The reference pages under docs/reference are rendered from the tables the binary reads, so a
person reading them sees what `yi` does today. `--check` (the default) fails when a page differs
from its rendering, `--write` renders them, `--selfcheck` proves a changed table is caught."""
import pathlib
import re
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from _common import ROOT, fail  # noqa: E402

OUT = "docs/reference"
SOURCES = {
    "commands": "crates/cli/src/commands.rs",
    "plugins": "crates/tools/src/plugin.rs",
    "permission": "crates/permission/src/lib.rs",
    "settings": "crates/types/src/settings.json",
    "slash": "crates/tui/src/commands.rs",
    "keymap": "crates/tui/src/keymap.rs",
}
WRITE = "python3 scripts/guardrails/check_docs_reference.py --write"


def head(title, sources):
    names = ", ".join(f"`{SOURCES[s]}`" for s in sources)
    return f"# {title}\n\nRendered from {names} by `{WRITE}`. Edit the source, then run it.\n\n"


def cell(text):
    return text.replace("|", "\\|").replace("\n", " ")


def cli(text):
    verbs = re.findall(r'Verb \{ name: "([^"]+)".*?summary: "([^"]+)" \}', text)
    flags = re.findall(r'Flag \{ name: "([^"]+)", value: (?:None|Some\("([^"]+)"\)), summary: "([^"]+)" \}', text)
    if not verbs or not flags:
        return None
    rows = ["| verb | what it does |", "|---|---|"]
    rows += [f"| `yi {name}` | {cell(summary)} |" for name, summary in verbs]
    rows += ["", "| flag | what it does |", "|---|---|"]
    rows += [f"| `--{name}{f' <{value}>' if value else ''}` | {cell(summary)} |" for name, value, summary in flags]
    intro = ("`yi <words>` with no verb asks the model; bare `yi` on a terminal opens the console. "
             "`yi --help` prints these tables, and `yi <verb>` with a wrong word prints that verb's usage.\n\n")
    return head("Command line", ["commands"]) + intro + "\n".join(rows) + "\n"


def rust_string(raw):
    return re.sub(r"\\\n\s*", "", raw).replace('\\"', '"')


def plugins(text, permission):
    start = text.find("pub const PLUGINS")
    body = text[start:text.find("\n];", start)] if start >= 0 else ""
    consts = dict(re.findall(r'pub const (\w+): &str = "([^"]+)";', text))
    reexport = re.search(r"pub use (\w+)::\{[^}]*VERSION as BROWSER_VERSION", permission)
    if reexport:
        module = (ROOT / f"crates/permission/src/{reexport[1]}.rs").read_text()
        consts["yi_permission::BROWSER_VERSION"] = re.search(r'pub const VERSION: &str = "([^"]+)"', module)[1]
    found = []
    for block in body.split("\n    Plugin {")[1:]:
        name = re.search(r'\n        name: (?:"([^"]+)"|([\w:]+)),', block)
        version = re.search(r'\n        version: (?:"([^"]+)"|([\w:]+)),', block)
        summary = re.search(r'\n        summary: "((?:[^"\\]|\\.)*)"', block, re.S)
        shape = re.search(r"\n        shape: Shape::(\w+),", block)
        if not (name and version and summary and shape):
            return None
        found.append((name[1] or consts.get(name[2]), version[1] or consts.get(version[2]),
                      rust_string(summary[1]), shape[1]))
    if not found or any(None in row for row in found):
        return None
    how = {"Program": "`--all`", "Tree": "`--all`", "Host": "by name: it acts on this machine",
           "Engine": "by name, or `yi local install`"}
    rows = ["| plugin | version | what it gives you | installed by |", "|---|---|---|---|"]
    rows += [f"| `{n}` | {v} | {cell(s)} | {how.get(k, k)} |" for n, v, s, k in found]
    intro = ("A plugin is an outside program Yi downloads, checks against a pinned sha256 and keeps in "
             "`~/.yi/plugins/<name>/<version>/`. `yi plugin add <name>` installs one, "
             "`yi plugin add --all` every one marked `--all`, and `yi plugin list` shows what is installed.\n\n")
    return head("Plugins", ["plugins", "permission"]) + intro + "\n".join(rows) + "\n"


def config(settings, keymap):
    import json
    try:
        rows = json.loads(settings)
    except ValueError:
        return None
    actions = re.findall(r'"([a-z-]+)" => Ok\(Self::', keymap)
    if not rows or not actions:
        return None
    applies = {"live": "at once", "nextSession": "next session", "daemonRestart": "daemon restart",
               "consoleRestart": "console restart", "soloTui": "next solo chat"}
    out = [head("Configuration", ["settings", "keymap"]) +
           "`~/.yi/config.json` is the one config file. Every key is optional, and an unknown key is an "
           "error that names it. The console's settings pane (`⌥,`) and Yi Desktop's settings edit the same "
           "file; `yi debug config` prints what Yi read, secrets redacted.\n"]
    tabs = []
    for row in rows:
        if row["tab"] not in tabs:
            tabs.append(row["tab"])
    for tab in tabs:
        out += [f"\n## {tab}\n", "| key | what it does | takes effect |", "|---|---|---|"]
        for row in rows:
            if row["tab"] == tab:
                kind = row["kind"]
                takes = f" One of {', '.join(f'`{o}`' for o in kind['options'])}." if kind.get("options") else ""
                out.append(f"| `{row['id']}` | {cell(row['help'])}.{takes} | {applies.get(row['applies'], row['applies'])} |")
    out += ["\n## Keys\n",
            "`keys` binds a keystroke in the chat composer to an action, such as "
            '`"keys": {"ctrl-j": "insert-newline"}`. A keystroke is `ctrl-`, `alt-` and `shift-` before a key. '
            "Up and down are bound to `history-prev` and `history-next` unless a config moves them: at the "
            "edge row of the box they recall the last prompt, and up takes back a message still waiting to "
            "be sent so it can be edited. The actions:\n", ", ".join(f"`{a}`" for a in actions) + ".\n"]
    return "\n".join(out)


def slash(text):
    start = text.find("SLASH_COMMANDS")
    body = text[start:text.find("];", start)] if start >= 0 else ""
    rows = re.findall(r'\(\s*"([^"]+)",\s*"([^"]+)",?\s*\)', body)
    if not rows:
        return None
    table = ["| command | what it does |", "|---|---|"] + [f"| `/{n}` | {cell(d)} |" for n, d in rows]
    intro = ("Type `/` in a chat to open the list, Tab to fill the highlighted command and Enter to run it. "
             "The same commands reach a session over ACP as `_yi/slash`.\n\n")
    return head("Slash commands", ["slash"]) + intro + "\n".join(table) + "\n"


def render(read):
    return {
        "cli.md": cli(read("commands")),
        "plugins.md": plugins(read("plugins"), read("permission")),
        "config.md": config(read("settings"), read("keymap")),
        "slash-commands.md": slash(read("slash")),
    }


def problems(pages, read_page):
    out = []
    for name, text in pages.items():
        if text is None:
            out.append(f"{OUT}/{name}: its source table no longer parses; fix the reader in this script")
        elif read_page(name) != text:
            out.append(f"{OUT}/{name} differs from its source; run `{WRITE}`")
    return out


def tree_read(key):
    return (ROOT / SOURCES[key]).read_text()


def page_read(name):
    path = ROOT / OUT / name
    return path.read_text() if path.is_file() else None


def selfcheck():
    pages = render(tree_read)
    bad = [name for name, text in pages.items() if text is None]
    if bad:
        return [f"the tree's tables do not render: {bad}"]
    errs = []
    if problems(pages, pages.get):
        errs.append("pages equal to their rendering read as stale")
    edits = {
        "commands": ('Verb { name: "ask"', 'Verb { name: "asks"'),
        "plugins": ('version: "0.6.5"', 'version: "0.6.6"'),
        "settings": ('"id": "model"', '"id": "modelx"'),
        "slash": ('("new", "start a session")', '("fresh", "start a session")'),
    }
    for key, (old, new) in edits.items():
        if old not in tree_read(key):
            errs.append(f"selfcheck fixture for {key} is gone from {SOURCES[key]}: {old}")
            continue
        changed = render(lambda k, key=key, old=old, new=new: tree_read(k).replace(old, new) if k == key else tree_read(k))
        if not problems(changed, pages.get):
            errs.append(f"a changed {SOURCES[key]} left every page fresh")
    broken = render(lambda k: tree_read(k).replace("Verb {", "Gone {") if k == "commands" else tree_read(k))
    if not any("cli.md" in e and "no longer parses" in e for e in problems(broken, pages.get)):
        errs.append("a table that no longer parses was not named")
    return errs


def main():
    if "--selfcheck" in sys.argv:
        return fail(selfcheck(), "docs_reference selfcheck")
    pages = render(tree_read)
    if "--write" in sys.argv:
        (ROOT / OUT).mkdir(parents=True, exist_ok=True)
        for name, text in pages.items():
            if text is not None:
                (ROOT / OUT / name).write_text(text)
    errs = problems(pages, page_read)
    return fail(errs, f"docs_reference ({len(pages)} pages)")


if __name__ == "__main__":
    sys.exit(main() or 0)
