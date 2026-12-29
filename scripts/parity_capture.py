#!/usr/bin/env python3
"""Capture provider requests locally, redacting credentials, and report parity fields.

Stands in for a provider endpoint on 127.0.0.1 so a client can be pointed at it. Each
record keeps header names in send order with credential values replaced, the model id,
transport, auth kind, catalog source, cache key presence, a stable-prefix hash and the
normalized cache usage. No network and no keys are needed for the selfcheck.

    parity_capture.py --selfcheck
    parity_capture.py --serve [--port 0] [--out capture.jsonl] [--catalog-source bundled]
    parity_capture.py --report capture.jsonl
"""

import argparse
import hashlib
import http.client
import json
import pathlib
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

SECRET_HEADERS = frozenset({
    "authorization",
    "proxy-authorization",
    "x-api-key",
    "api-key",
    "apikey",
    "cookie",
    "set-cookie",
    "x-auth-token",
    "authentication",
})
SECRET_PARTS = ("token", "secret", "password", "credential")
VOLATILE_KEYS = frozenset({
    "stream",
    "stream_options",
    "store",
    "metadata",
    "generate",
    "previous_response_id",
    "max_output_tokens",
    "max_tokens",
    "prompt_cache_key",
    "prompt_cache_options",
    "temperature",
    "top_p",
    "user",
})
BODY_SECRET_KEYS = frozenset({
    "api_key",
    "apikey",
    "access_token",
    "refresh_token",
    "authorization",
    "secret",
    "password",
})
REPORT_FIELDS = (
    "provider",
    "transport",
    "auth_kind",
    "model",
    "catalog_source",
    "cache_key_present",
    "cache_key_kind",
    "cache_key_hash",
    "stable_prefix_hash",
    "cache_usage",
    "path",
    "body_encoding",
)
ZSTD_MAGIC = b"\x28\xb5\x2f\xfd"

CLAUDE_PAYLOAD = {
    "id": "msg_capture",
    "type": "message",
    "role": "assistant",
    "model": "claude-sonnet-5-6",
    "content": [{"type": "text", "text": "ok"}],
    "usage": {
        "input_tokens": 100,
        "cache_read_input_tokens": 800,
        "cache_creation_input_tokens": 100,
        "output_tokens": 5,
    },
    "stop_reason": "end_turn",
}
CODEX_PAYLOAD = {
    "id": "resp_capture",
    "object": "response",
    "status": "completed",
    "usage": {
        "input_tokens": 1000,
        "input_tokens_details": {"cached_tokens": 800},
        "output_tokens": 5,
    },
}


def redact_header(name, value):
    lower = name.lower()
    if lower in SECRET_HEADERS or any(part in lower for part in SECRET_PARTS):
        return "<redacted>"
    return value


def redact_body(value):
    if isinstance(value, dict):
        return {
            key: "<redacted>" if key.lower() in BODY_SECRET_KEYS else redact_body(item)
            for key, item in value.items()
        }
    if isinstance(value, list):
        return [redact_body(item) for item in value]
    return value


def canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode()


def stable_prefix(body):
    """The body without per-call knobs and without the trailing transient message."""
    if not isinstance(body, dict):
        return body
    prefix = {key: value for key, value in body.items() if key not in VOLATILE_KEYS}
    for key in ("messages", "input"):
        items = prefix.get(key)
        if isinstance(items, list):
            prefix[key] = items[:-1]
    return prefix


def stable_prefix_hash(body):
    return hashlib.sha256(canonical(stable_prefix(body))).hexdigest()[:16]


def has_cache_control(value):
    if isinstance(value, dict):
        if "cache_control" in value:
            return True
        return any(has_cache_control(item) for item in value.values())
    if isinstance(value, list):
        return any(has_cache_control(item) for item in value)
    return False


def cache_key_info(body):
    if not isinstance(body, dict):
        return {"present": False, "kind": "none", "hash": None}
    key = body.get("prompt_cache_key")
    if isinstance(key, str) and key:
        return {
            "present": True,
            "kind": "prompt_cache_key",
            "hash": hashlib.sha256(key.encode()).hexdigest()[:12],
        }
    if has_cache_control(body):
        return {"present": True, "kind": "cache_control", "hash": None}
    return {"present": False, "kind": "none", "hash": None}


def provider_of(path, headers):
    if "/messages" in path:
        return "anthropic"
    if "/responses" in path:
        names = {name.lower() for name, _ in headers}
        if {"session-id", "originator", "x-codex-turn-metadata"} & names:
            return "openai-codex"
        return "openai-responses"
    return "unknown"


def transport_of(headers):
    lower = {name.lower(): value.lower() for name, value in headers}
    if "websocket" in lower.get("upgrade", ""):
        return "websocket"
    return "http"


def auth_kind_of(provider, headers):
    lower = {name.lower(): value for name, value in headers}
    if "x-api-key" in lower:
        return "api-key"
    authorization = lower.get("authorization", "")
    if authorization.lower().startswith("bearer "):
        if provider == "openai-codex":
            return "oauth"
        if "oauth" in lower.get("anthropic-beta", ""):
            return "oauth"
        return "api-key"
    return "none"


def decode_body(raw, headers):
    encoding = {name.lower(): value for name, value in headers}.get("content-encoding", "")
    if raw.startswith(ZSTD_MAGIC) or "zstd" in encoding.lower():
        try:
            from compression import zstd  # type: ignore[import-not-found]
        except ImportError:
            return None, "zstd"
        try:
            raw = zstd.decompress(raw)
        except Exception:
            return None, "zstd"
    try:
        return json.loads(raw.decode("utf-8", "replace")), "json"
    except ValueError:
        return None, "json"


def cache_usage(input_tokens, cache_read, cache_write, output_tokens):
    total = input_tokens + cache_read + cache_write
    warm_share = round(cache_read / total, 4) if total else 0.0
    return {
        "input": input_tokens,
        "cache_read": cache_read,
        "cache_write": cache_write,
        "output": output_tokens,
        "warm_share": warm_share,
    }


def usage_summary(provider, payload):
    if provider == "anthropic":
        usage = payload.get("usage") or {}
        return cache_usage(
            int(usage.get("input_tokens") or 0),
            int(usage.get("cache_read_input_tokens") or 0),
            int(usage.get("cache_creation_input_tokens") or 0),
            int(usage.get("output_tokens") or 0),
        )
    usage = payload.get("usage") or (payload.get("response") or {}).get("usage") or {}
    total = int(usage.get("input_tokens") or 0)
    cached = int((usage.get("input_tokens_details") or {}).get("cached_tokens") or 0)
    return cache_usage(max(total - cached, 0), cached, 0, int(usage.get("output_tokens") or 0))


def capture(method, path, headers, raw, catalog_source, usage_payload):
    body, encoding = decode_body(raw, headers)
    provider = provider_of(path, headers)
    key = cache_key_info(body)
    return {
        "method": method,
        "path": path,
        "provider": provider,
        "transport": transport_of(headers),
        "auth_kind": auth_kind_of(provider, headers),
        "model": body.get("model") if isinstance(body, dict) else None,
        "catalog_source": catalog_source,
        "cache_key_present": key["present"],
        "cache_key_kind": key["kind"],
        "cache_key_hash": key["hash"],
        "stable_prefix_hash": stable_prefix_hash(body) if isinstance(body, dict) else None,
        "cache_usage": usage_summary(provider, usage_payload),
        "body_encoding": encoding,
        "body_bytes": len(raw),
        "body_keys": sorted(body.keys()) if isinstance(body, dict) else [],
        "headers": [[name, redact_header(name, value)] for name, value in headers],
    }


def report_row(record):
    return {field: record.get(field) for field in REPORT_FIELDS}


def response_for(path):
    if "/messages" in path:
        events = [
            ("message_start", {"type": "message_start", "message": CLAUDE_PAYLOAD}),
            ("message_stop", {"type": "message_stop"}),
        ]
        stream = "".join(
            f"event: {name}\ndata: {json.dumps(data, separators=(',', ':'))}\n\n"
            for name, data in events
        )
        return stream.encode(), "text/event-stream", CLAUDE_PAYLOAD
    if "/responses" in path:
        event = {"type": "response.completed", "response": CODEX_PAYLOAD}
        stream = f"event: response.completed\ndata: {json.dumps(event, separators=(',', ':'))}\n\n"
        return stream.encode(), "text/event-stream", CODEX_PAYLOAD
    return json.dumps(CODEX_PAYLOAD).encode(), "application/json", CODEX_PAYLOAD


class CaptureHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def handle_any(self):
        size = int(self.headers.get("content-length") or 0)
        raw = self.rfile.read(size) if size else b""
        payload_bytes, kind, payload = response_for(self.path)
        record = capture(
            self.command,
            self.path,
            list(self.headers.items()),
            raw,
            self.server.catalog_source,
            payload,
        )
        self.server.records.append(record)
        if self.server.out is not None:
            self.server.out.write(json.dumps(record, separators=(",", ":")) + "\n")
            self.server.out.flush()
        self.send_response(200)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(payload_bytes)))
        self.end_headers()
        self.wfile.write(payload_bytes)

    do_GET = do_POST = handle_any


def serve(port, out_path, catalog_source):
    server = ThreadingHTTPServer(("127.0.0.1", port), CaptureHandler)
    server.records = []
    server.catalog_source = catalog_source
    server.out = pathlib.Path(out_path).open("a", encoding="utf-8") if out_path else None
    threading.Thread(target=server.serve_forever, daemon=True).start()
    print(f"parity_capture: listening on http://127.0.0.1:{server.server_address[1]}", flush=True)
    try:
        threading.Event().wait()
    except KeyboardInterrupt:
        pass
    finally:
        if server.out is not None:
            server.out.close()
        server.shutdown()
    return 0

def post(port, path, headers, body):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=10)
    try:
        connection.putrequest("POST", path)
        for name, value in headers:
            connection.putheader(name, value)
        connection.putheader("content-length", str(len(body)))
        connection.endheaders(body)
        response = connection.getresponse()
        response.read()
        assert response.status == 200, response.status
    finally:
        connection.close()


def codex_body():
    return {
        "model": "gpt-5.4",
        "instructions": "You are Yi, a coding agent.",
        "prompt_cache_key": "cachekey-codex-777",
        "store": False,
        "stream": True,
        "input": [
            {"role": "user", "content": [{"type": "input_text", "text": "read a file"}]},
            {"role": "assistant", "content": [{"type": "output_text", "text": "done"}]},
            {"role": "developer", "content": [{"type": "input_text", "text": "turn tail"}]},
        ],
        "tools": [{"type": "function", "name": "read", "parameters": {"type": "object"}}],
    }


def claude_body():
    return {
        "model": "claude-sonnet-5-6",
        "max_tokens": 32000,
        "stream": True,
        "system": [
            {
                "type": "text",
                "text": "You are Yi, a coding agent.",
                "cache_control": {"type": "ephemeral"},
            }
        ],
        "tools": [{"name": "read", "input_schema": {"type": "object"}}],
        "messages": [
            {"role": "user", "content": [{"type": "text", "text": "read a file"}]},
            {"role": "assistant", "content": [{"type": "text", "text": "done"}]},
            {
                "role": "user",
                "content": [{"type": "text", "text": "turn tail", "cache_control": {"type": "ephemeral"}}],
            },
        ],
    }


def selfcheck():
    server = ThreadingHTTPServer(("127.0.0.1", 0), CaptureHandler)
    server.records = []
    server.catalog_source = "bundled"
    server.out = None
    threading.Thread(target=server.serve_forever, daemon=True).start()
    port = server.server_address[1]
    codex_secret = "fixture-codex-token"
    claude_secret = "claude-fixture"
    api_key_secret = "api-key-fixture"
    try:
        post(
            port,
            "/responses",
            [
                ("Authorization", f"Bearer {codex_secret}"),
                ("content-type", "application/json"),
                ("accept", "text/event-stream"),
                ("session-id", "session-codex-key-777"),
                ("originator", "codex_cli_rs"),
            ],
            json.dumps(codex_body()).encode(),
        )
        post(
            port,
            "/v1/messages",
            [
                ("Authorization", f"Bearer {claude_secret}"),
                ("anthropic-beta", "oauth-2025-04-20,claude-code-20250219"),
                ("anthropic-version", "2023-06-01"),
                ("content-type", "application/json"),
            ],
            json.dumps(claude_body()).encode(),
        )
        post(
            port,
            "/v1/messages",
            [
                ("x-api-key", api_key_secret),
                ("anthropic-version", "2023-06-01"),
                ("content-type", "application/json"),
            ],
            json.dumps(claude_body()).encode(),
        )
    finally:
        server.shutdown()

    codex, claude, claude_key = server.records
    assert codex["provider"] == "openai-codex", codex
    assert codex["transport"] == "http", codex
    assert codex["auth_kind"] == "oauth", codex
    assert codex["model"] == "gpt-5.4", codex
    assert codex["catalog_source"] == "bundled", codex
    assert codex["cache_key_present"] is True, codex
    assert codex["cache_key_kind"] == "prompt_cache_key", codex
    assert len(codex["stable_prefix_hash"]) == 16, codex["stable_prefix_hash"]
    assert codex["cache_usage"] == {
        "input": 200,
        "cache_read": 800,
        "cache_write": 0,
        "output": 5,
        "warm_share": 0.8,
    }, codex["cache_usage"]
    sent = ["Authorization", "content-type", "accept", "session-id", "originator"]
    names = [name for name, _ in codex["headers"]]
    assert [name for name in names if name in sent] == sent, names
    assert claude["provider"] == "anthropic", claude
    assert claude["auth_kind"] == "oauth", claude
    assert claude["model"] == "claude-sonnet-5-6", claude
    assert claude["cache_key_present"] is True, claude
    assert claude["cache_key_kind"] == "cache_control", claude
    assert claude["cache_usage"] == {
        "input": 100,
        "cache_read": 800,
        "cache_write": 100,
        "output": 5,
        "warm_share": 0.8,
    }, claude["cache_usage"]
    assert claude_key["auth_kind"] == "api-key", claude_key

    dumped = "\n".join(
        json.dumps(record)
        for record in server.records
    ) + "\n" + "\n".join(
        json.dumps(report_row(record)) for record in server.records
    )
    for secret in (codex_secret, claude_secret, api_key_secret):
        assert secret not in dumped, f"secret leaked: {secret}"
    for record in server.records:
        values = dict((name.lower(), value) for name, value in record["headers"])
        for name in ("authorization", "x-api-key"):
            if name in values:
                assert values[name] == "<redacted>", values[name]

    base = codex_body()
    tailed = codex_body()
    tailed["input"][-1] = {"role": "developer", "content": [{"type": "input_text", "text": "next tail"}]}
    tailed["max_output_tokens"] = 4096
    tailed["stream"] = False
    assert stable_prefix_hash(base) == stable_prefix_hash(tailed)
    moved = codex_body()
    moved["instructions"] = "You are someone else."
    assert stable_prefix_hash(base) != stable_prefix_hash(moved)
    no_key = codex_body()
    del no_key["prompt_cache_key"]
    assert cache_key_info(no_key)["present"] is False
    no_mark = claude_body()
    del no_mark["system"][0]["cache_control"]
    no_mark["messages"][-1]["content"][0].pop("cache_control")
    assert cache_key_info(no_mark)["present"] is False

    ws = capture(
        "POST",
        "/responses",
        [("Authorization", "Bearer ws-secret-value"), ("Upgrade", "websocket")],
        b"{}",
        "cache",
        CODEX_PAYLOAD,
    )
    assert ws["transport"] == "websocket", ws
    assert ws["auth_kind"] == "api-key", ws
    assert "ws-secret-value" not in json.dumps(ws)
    zst = capture(
        "POST",
        "/responses",
        [("content-type", "application/json")],
        ZSTD_MAGIC + b"\x00",
        "bundled",
        CODEX_PAYLOAD,
    )
    assert zst["body_encoding"] == "zstd", zst
    assert zst["model"] is None, zst
    assert cache_usage(0, 0, 0, 0)["warm_share"] == 0.0
    redacted = redact_body({"api_key": "plain-secret", "nested": [{"access_token": "plain-secret"}]})
    assert "plain-secret" not in json.dumps(redacted)

    rows = [report_row(record) for record in server.records]
    for row in rows:
        for field in REPORT_FIELDS:
            assert field in row, field
    for provider in ("openai-codex", "anthropic"):
        assert any(row["provider"] == provider for row in rows), provider

    print("parity_capture: selfcheck ok")
    return 0


def report(path):
    for line in pathlib.Path(path).read_text(encoding="utf-8").splitlines():
        if line.strip():
            print(json.dumps(report_row(json.loads(line)), separators=(",", ":")))
    return 0


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--selfcheck", action="store_true")
    parser.add_argument("--serve", action="store_true")
    parser.add_argument("--report", type=pathlib.Path)
    parser.add_argument("--port", type=int, default=0)
    parser.add_argument("--out", type=pathlib.Path)
    parser.add_argument("--catalog-source", default="bundled")
    args = parser.parse_args(argv)
    if args.selfcheck:
        return selfcheck()
    if args.serve:
        return serve(args.port, args.out, args.catalog_source)
    if args.report:
        return report(args.report)
    parser.print_usage(sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
