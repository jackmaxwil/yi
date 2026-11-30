"""A loopback chat-completions endpoint standing in for a model behind a daemon, whose workers take
no `--faux` cassette. A prompt `run <command>` gets one `bash` call, `say <text>` gets the text
(a schema's instruction after it dropped), a tool result gets "ran", anything else "gateway: <prompt>"; the Rust custom-provider tests do the same."""
import http.server, json, re, threading


def chunks(delta, finish=None):
    return f"data: {json.dumps({'choices': [{'index': 0, 'delta': delta, 'finish_reason': finish}]})}\n\n"


def said(message):
    text = message.get("content")
    text = text if isinstance(text, str) else "".join(p.get("text", "") for p in text or () if isinstance(p, dict))
    return re.sub(r"<yi_internal_context.*?</yi_internal_context>", "", text, flags=re.S).strip()


def answer(body):
    """The newest tool result or user text decides; Yi appends its environment as a user message."""
    for message in reversed(body.get("messages") or []):
        if message.get("role") == "tool":
            return chunks({"role": "assistant", "content": "ran"}) + chunks({}, "stop")
        text = said(message) if message.get("role") == "user" else ""
        if text.startswith("say "):
            return chunks({"role": "assistant", "content": text[4:].split("\n\n")[0]}) + chunks({}, "stop")
        if text.startswith("run ") and body.get("tools"):
            call = {"index": 0, "id": "call_1", "type": "function",
                    "function": {"name": "bash", "arguments": json.dumps({"command": text[4:]})}}
            return chunks({"role": "assistant", "tool_calls": [call]}) + chunks({}, "tool_calls")
        if text:
            return chunks({"role": "assistant", "content": f"gateway: {text}"}) + chunks({}, "stop")
    return chunks({"role": "assistant", "content": "gateway:"}) + chunks({}, "stop")


class Handler(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length", 0))) or b"{}")
        out = (answer(body) + "data: [DONE]\n\n").encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)

    def log_message(self, *_):
        pass


def serve():
    """(the server, its provider config block); `server.shutdown()` stops it."""
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    port = server.server_address[1]
    provider = {"baseUrl": f"http://127.0.0.1:{port}/v1", "apiKey": "loopback",
                "models": [{"id": "m1", "contextWindow": 200000, "maxTokens": 8000}]}
    return server, {"loop": provider}
