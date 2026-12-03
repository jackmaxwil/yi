"""A scripted model for tests: Yi's own stand-in provider (`faux/faux-1`) replaying a cassette, so a
program is tested with no key and no spend.

    with yi_sdk.testing.faux(replies=["LGTM"]) as model:
        assert yi_sdk.ask("Review.", model=model).text == "LGTM"

A reply is a string, or `{"tool": name, "args": {...}}` for a tool call the model makes; a dict reply
may add `"text"` (a text reply) and `"tokens"`, the fresh input tokens it reports spending."""
import json, os, tempfile

ZERO = {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "total": 0}


def message(reply, at):
    """One cassette line: an assistant message in the shape Yi's session store writes."""
    called = isinstance(reply, dict) and "tool" in reply
    if called:
        content = [{"type": "toolCall", "id": reply.get("id", f"call{at}"), "name": reply["tool"],
                    "arguments": reply.get("args", {})}]
    else:
        content = [{"type": "text", "text": str(reply.get("text", "") if isinstance(reply, dict) else reply)}]
    spent = reply.get("tokens", 0) if isinstance(reply, dict) else 0
    usage = {"input": spent, "output": 0, "cacheRead": 0, "cacheWrite": 0, "totalTokens": spent, "cost": ZERO}
    return {"role": "assistant", "content": content, "api": "faux", "provider": "faux", "model": "faux-1",
            "usage": usage, "stopReason": "toolUse" if called else "stop", "timestamp": 0}


class Faux:
    """Pass as `model=`; the cassette file lives until the `with` block ends."""

    def __init__(self, replies):
        self.path = None
        if replies:
            fd, self.path = tempfile.mkstemp(prefix="yi-sdk-faux-", suffix=".jsonl")
            with os.fdopen(fd, "w") as out:
                out.writelines(json.dumps(message(r, at)) + "\n" for at, r in enumerate(replies))

    def flags(self):
        return ["--model", "faux/faux-1", *(["--faux", self.path] if self.path else [])]

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        if self.path:
            os.unlink(self.path)


def faux(replies=()):
    """A stand-in model answering from `replies` in order; with none, it answers `faux: `."""
    return Faux(replies)
