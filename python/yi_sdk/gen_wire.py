"""Generate yi_sdk/_wire.py, the Python classes for Yi's `AgentEvent` and the shapes it holds,
from the locked Rust definitions in scripts/guardrails/baselines/schemas.lock.

    python3 python/yi_sdk/gen_wire.py           write the module
    python3 python/yi_sdk/gen_wire.py --check   exit 1 when the committed module is not what the lock gives

Only the shapes in ROOTS become classes; a field of any other type keeps its JSON as decoded. A
class reads by field or wire name as by attribute, as the kernel's own replies do, and `RLM_RUN_KWARGS`
is the `rlm.run` keyword list the Rust side holds, read from its one definition.
The lock is normalized Rust source, so this reads the subset of serde it uses: `tag`,
`rename_all`, `rename`, `skip` and `untagged`."""
import json, keyword, pathlib, re, sys

HERE = pathlib.Path(__file__).resolve().parent
LOCK = HERE.parents[1] / "scripts/guardrails/baselines/schemas.lock"
OUT = HERE / "src/yi_sdk/_wire.py"
KWARGS = HERE.parents[1] / "crates/types/src/host_verb.rs"
ROOTS = ("event::AgentEvent", "event::AssistantMessageEvent", "event::ToolResult", "event::Wait",
         "event::RunEnd", "message::AgentMessage", "message::Content", "message::Usage",
         "message::Cost", "message::StopReason", "subagent::ChildUpdate", "subagent::ChildStatus",
         "acp_update::AcpTurn", "ask_close::CheckLine", "wire::SessionStats", "host_verb::HostSpawnReply",
         "host_verb::HostWaitReply", "host_verb::HostResultReply", "host_verb::HostMember",
         "host_verb::HostSubagent", "host_verb::HostInterruptReply", "host_verb::HostDeleteReply",
         "host_verb::HostReceipt", "host_verb::HostRevokeReply", "host_verb::HostExtendPayload",
         "host_verb::HostExtendReply", "host_verb::HostModel",
         "host_verb::HostReceipts", "host_verb::HostRequestReply", "host_verb::HostAgent",
         "host_verb::HostReceiveReply", "host_verb::HostTreeFork", "host_verb::HostTreeDiff",
         "host_verb::HostTreeMerge", "host_verb::HostTreeDiscard", "host_verb::HostMemorySaved",
         "host_verb::HostMemoryNote", "host_verb::HostMemoryForgot", "host_verb::HostMemoryHits",
         "host_verb::HostMemoryHit", "mail::Envelope", "schedule::Job", "goal::Goal",
         "host_verb::HostWatchCancelled", "host_verb::HostHeartbeatDeleted", "host_verb::HostPlanReply",
         "host_verb::HostCompactStatus", "host_verb::HostWatchCheck", "host_verb::HostTreeCheck",
         "host_verb::HostHeartbeat", "host_verb::HostWorktreeMerge", "host_verb::HostChangedFile",
         "host_verb::HostWorktreeDiscard", "entry::Entry")
PAIRS = {"(": ")", "<": ">", "{": "}", "[": "]"}


def split_top(text, sep=","):
    """Split on `sep` outside brackets; `->` and lifetimes do not occur in the lock."""
    parts, depth, cur = [], 0, ""
    for ch in text:
        if ch in PAIRS:
            depth += 1
        elif ch in PAIRS.values():
            depth -= 1
        if ch == sep and depth == 0:
            parts.append(cur.strip())
            cur = ""
        else:
            cur += ch
    return [p for p in [*parts, cur.strip()] if p]


def take_attrs(text):
    """(serde keys, rest): every leading `#[...]` removed, the serde ones parsed."""
    serde, text = {}, text.strip()
    while text.startswith("#["):
        depth, end = 0, 1
        for end, ch in enumerate(text[1:], 1):
            depth += ch == "["
            depth -= ch == "]"
            if depth == 0:
                break
        inner = text[2:end]
        if inner.startswith("serde("):
            for item in split_top(inner[6:-1]):
                key, _, value = item.partition("=")
                serde[key.strip()] = value.strip().strip('"') if value else True
        text = text[end + 1:].strip()
    return serde, text


def rename(name, rule):
    words = re.sub(r"(?<!^)(?=[A-Z])", "_", name).lower().split("_") if name[:1].isupper() else name.split("_")
    if rule == "snake_case":
        return "_".join(words)
    if rule == "camelCase":
        return words[0] + "".join(w.capitalize() for w in words[1:])
    if rule == "lowercase":
        return "".join(words)
    return name


def fields_of(body, rule):
    out = []
    for item in split_top(body):
        serde, rest = take_attrs(item)
        name, _, kind = rest.removeprefix("pub ").partition(":")
        if serde.get("skip") is True:
            continue
        name = name.strip()
        out.append((name + "_" if keyword.iskeyword(name) else name, serde.get("rename") or rename(name, rule),
                    kind.strip()))
    return out


def braces(text):
    start = text.index("{")
    return text[start + 1:text.rindex("}")]


def parse(key, text):
    serde, rest = take_attrs(text)
    name = key.split("::")[1]
    if rest.startswith("pub struct"):
        return {"name": name, "kind": "struct", "fields": fields_of(braces(rest), serde.get("rename_all"))}
    variants = []
    for item in split_top(braces(rest)):
        vserde, vrest = take_attrs(item)
        vname = re.match(r"\w+", vrest).group(0)
        if vserde.get("untagged") or vserde.get("skip") or vname == "Other":
            continue
        tag = vserde.get("rename") or rename(vname, serde.get("rename_all"))
        fields = fields_of(braces(vrest), vserde.get("rename_all")) if "{" in vrest else []
        variants.append((vname, tag, fields))
    kind = "tagged" if "tag" in serde else "unit"
    return {"name": name, "kind": kind, "tag": serde.get("tag"), "variants": variants}


def dataclass_lines(name, fields, indent):
    pad = " " * indent
    lines = [f"{pad}@dataclass(frozen=True)", f"{pad}class {name}:"]
    lines += [f"{pad}    {f}: object = None" for f, _, _ in fields]
    wire = ", ".join(f"{f!r}: ({w!r}, {t!r})" for f, w, t in fields)
    lines.append(f"{pad}    WIRE = {{{wire}}}")
    lines.append(f"{pad}    __getitem__ = _key")
    return lines


def render(lock, rust):
    shapes = [parse(key, lock[key]) for key in ROOTS]
    kwargs = re.findall(r'"(\w+)"', re.search(r"RLM_RUN_KWARGS: \[&str; \d+\] = \[(.*?)\];", rust, re.S)[1])
    out = ['"""Generated by python/yi_sdk/gen_wire.py from schemas.lock; do not edit."""',
           "from dataclasses import dataclass", "", "",
           "def _key(self, key):",
           "    # By field or by wire name, as the kernel's replies read: env['from'] is env.from_.",
           "    field = key if key in self.WIRE else next((f for f, (w, _) in self.WIRE.items() if w == key), None)",
           "    if field is None:", "        raise KeyError(key)", "    return getattr(self, field)", "", "",
           f"RLM_RUN_KWARGS = {tuple(kwargs)!r}", "", ""]
    for shape in shapes:
        if shape["kind"] == "struct":
            out += dataclass_lines(shape["name"], shape["fields"], 0)
        elif shape["kind"] == "unit":
            out += [f"class {shape['name']}:", f"    VALUES = {tuple(t for _, t, _ in shape['variants'])!r}"]
        else:
            out += [f"class {shape['name']}:", f"    TAG = {shape['tag']!r}", ""]
            for vname, _, fields in shape["variants"]:
                out += dataclass_lines(vname, fields, 4) + [""]
            out += ["    @dataclass(frozen=True)", "    class Other:", "        raw: object = None", ""]
            tags = ", ".join(f"{t!r}: {v}" for v, t, _ in shape["variants"])
            out.append(f"    VARIANTS = {{{tags}}}")
        out += ["", ""]
    out.append("SHAPES = {" + ", ".join(f"{s['name']!r}: {s['name']}" for s in shapes) + "}")
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    text = render(json.loads(LOCK.read_text()), KWARGS.read_text())
    if "--check" in sys.argv:
        if not OUT.exists() or OUT.read_text() != text:
            sys.exit(f"{OUT.relative_to(HERE.parents[1])} is not what schemas.lock gives: "
                     "run python3 python/yi_sdk/gen_wire.py")
        print("ok   yi_sdk wire classes match schemas.lock")
    else:
        OUT.write_text(text)
