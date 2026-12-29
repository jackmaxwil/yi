#!/usr/bin/env python3
"""Report cache and parity signals from new session diagnostics, forward-only.

Reads session JSONL files and aggregates only requests that carry the current
cache diagnostic shape (a stable-key hash and a TTL). Older records are left
out and never read as header evidence: this report says nothing about
historical header parity, and it never stores message content or credential
values, including raw Authorization headers.

    python3 scripts/parity_report.py --selfcheck
    python3 scripts/parity_report.py [root]
"""

import argparse
import json
import pathlib
import sys
import tempfile

REPORT_VERSION = 1
DIAGNOSTIC_KIND = "cache"
ALLOWED_USAGE = ("input", "output", "cacheRead", "cacheWrite")
ALLOWED_TTL = ("5m", "1h")


def new_request(entry):
    message = entry.get("message") or {}
    if (
        entry.get("kind") != "entry"
        or entry.get("lane", "main") != "main"
        or message.get("role") != "assistant"
        or message.get("provider") in (None, "", "faux")
    ):
        return None
    usage = message.get("usage") or {}
    if usage.get("unknown"):
        return None
    numbers = {}
    for key in ALLOWED_USAGE:
        value = usage.get(key, 0)
        if not isinstance(value, int) or isinstance(value, bool) or value < 0:
            return None
        numbers[key] = value
    prompt = numbers["input"] + numbers["cacheRead"] + numbers["cacheWrite"]
    if prompt <= 0:
        return None
    cache_note = next(
        (
            note
            for note in message.get("diagnostics") or []
            if note.get("type") == DIAGNOSTIC_KIND
        ),
        None,
    )
    if cache_note is None:
        return None
    details = cache_note.get("details") or {}
    stable = details.get("stable")
    ttl = details.get("ttl")
    if not isinstance(stable, str) or not stable or ttl not in ALLOWED_TTL:
        return None
    upstream = next(
        (
            note.get("details", {}).get("provider")
            for note in message.get("diagnostics") or []
            if note.get("type") == "upstream"
        ),
        None,
    )
    return {
        "provider": str(message.get("provider") or ""),
        "model": str(message.get("model") or ""),
        "api": str(message.get("api") or ""),
        "prompt": prompt,
        "cache_read": numbers["cacheRead"],
        "cache_write": numbers["cacheWrite"],
        "input": numbers["input"],
        "output": numbers["output"],
        "stable": stable,
        "ttl": ttl,
        "upstream": upstream if isinstance(upstream, str) and upstream else None,
    }


def session_files(root):
    return sorted(pathlib.Path(root).glob("*/*.jsonl"))


def collect(root):
    rows = {}
    legacy = 0
    counted = 0
    for path in session_files(root):
        try:
            lines = path.read_text(errors="replace").splitlines()
        except OSError:
            continue
        for line in lines:
            try:
                entry = json.loads(line)
            except ValueError:
                continue
            message = entry.get("message") or {}
            if (
                entry.get("kind") != "entry"
                or message.get("role") != "assistant"
                or message.get("provider") in (None, "", "faux")
            ):
                continue
            request = new_request(entry)
            if request is None:
                if not message.get("usage", {}).get("unknown"):
                    legacy += 1
                continue
            counted += 1
            key = (request["provider"], request["model"], request["api"])
            row = rows.setdefault(
                key,
                {
                    "provider": request["provider"],
                    "model": request["model"],
                    "api": request["api"],
                    "requests": 0,
                    "prompt_tokens": 0,
                    "input_tokens": 0,
                    "cache_read_tokens": 0,
                    "cache_write_tokens": 0,
                    "output_tokens": 0,
                    "stable_keys": set(),
                    "ttl": {},
                    "upstreams": {},
                },
            )
            row["requests"] += 1
            row["prompt_tokens"] += request["prompt"]
            row["input_tokens"] += request["input"]
            row["cache_read_tokens"] += request["cache_read"]
            row["cache_write_tokens"] += request["cache_write"]
            row["output_tokens"] += request["output"]
            row["stable_keys"].add(request["stable"])
            row["ttl"][request["ttl"]] = row["ttl"].get(request["ttl"], 0) + 1
            if request["upstream"] is not None:
                row["upstreams"][request["upstream"]] = (
                    row["upstreams"].get(request["upstream"], 0) + 1
                )
    routes = []
    for row in sorted(rows.values(), key=lambda r: (r["provider"], r["model"], r["api"])):
        prompt = row["prompt_tokens"]
        route = {
            "provider": row["provider"],
            "model": row["model"],
            "api": row["api"],
            "requests": row["requests"],
            "prompt_tokens": prompt,
            "input_tokens": row["input_tokens"],
            "cache_read_tokens": row["cache_read_tokens"],
            "cache_write_tokens": row["cache_write_tokens"],
            "output_tokens": row["output_tokens"],
            "warm_share": round(row["cache_read_tokens"] / prompt, 4) if prompt else 0.0,
            "write_share": round(row["cache_write_tokens"] / prompt, 4) if prompt else 0.0,
            "stable_key_count": len(row["stable_keys"]),
            "ttl": dict(sorted(row["ttl"].items())),
            "upstreams": dict(sorted(row["upstreams"].items())),
        }
        routes.append(route)
    return {
        "version": REPORT_VERSION,
        "scope": "forward-only",
        "historical_header_parity": False,
        "requests": counted,
        "excluded_undiagnosed": legacy,
        "routes": routes,
    }


def render(report):
    return json.dumps(report, sort_keys=True, separators=(",", ":"))


def selfcheck():
    with tempfile.TemporaryDirectory() as tmp:
        root = pathlib.Path(tmp) / "sessions"
        project = root / "project"
        project.mkdir(parents=True)
        secret = "report-fixture"
        legacy_entry = {
            "kind": "entry",
            "lane": "main",
            "timestamp": 1000,
            "message": {
                "role": "assistant",
                "provider": "anthropic",
                "model": "claude-old",
                "api": "anthropic-messages",
                "usage": {"input": 100, "cacheRead": 0, "cacheWrite": 0},
                "diagnostics": [{"type": "cache", "details": {"elapsed_ms": 5}}],
                "content": [{"type": "text", "text": f"Authorization: Bearer {secret}"}],
            },
        }
        new_entries = [
            {
                "kind": "entry",
                "lane": "main",
                "timestamp": 2000,
                "message": {
                    "role": "assistant",
                    "provider": "anthropic",
                    "model": "claude-sonnet-5-6",
                    "api": "anthropic-messages",
                    "usage": {
                        "input": 100,
                        "output": 5,
                        "cacheRead": 800,
                        "cacheWrite": 100,
                    },
                    "diagnostics": [
                        {
                            "type": "cache",
                            "details": {"stable": "abc123def456", "ttl": "5m"},
                        }
                    ],
                    "content": [{"type": "text", "text": f"Authorization: Bearer {secret}"}],
                },
            },
            {
                "kind": "entry",
                "lane": "main",
                "timestamp": 3000,
                "message": {
                    "role": "assistant",
                    "provider": "anthropic",
                    "model": "claude-sonnet-5-6",
                    "api": "anthropic-messages",
                    "usage": {
                        "input": 50,
                        "output": 3,
                        "cacheRead": 750,
                        "cacheWrite": 200,
                    },
                    "diagnostics": [
                        {
                            "type": "cache",
                            "details": {"stable": "abc123def456", "ttl": "1h"},
                        },
                        {
                            "type": "upstream",
                            "details": {"provider": "Anthropic"},
                        },
                    ],
                    "content": [{"type": "text", "text": secret}],
                },
            },
            {
                "kind": "entry",
                "lane": "main",
                "timestamp": 4000,
                "message": {
                    "role": "assistant",
                    "provider": "openai",
                    "model": "gpt-5.4",
                    "api": "openai-codex-responses",
                    "usage": {
                        "input": 200,
                        "output": 7,
                        "cacheRead": 800,
                        "cacheWrite": 0,
                    },
                    "diagnostics": [
                        {
                            "type": "cache",
                            "details": {"stable": "fed987cba654", "ttl": "5m"},
                        },
                        {
                            "type": "upstream",
                            "details": {"provider": "OpenAI"},
                        },
                    ],
                },
            },
            {
                "kind": "entry",
                "lane": "main",
                "timestamp": 5000,
                "message": {
                    "role": "assistant",
                    "provider": "anthropic",
                    "model": "claude-sonnet-5-6",
                    "api": "anthropic-messages",
                    "usage": {"input": 0, "output": 0, "cacheRead": 0, "cacheWrite": 0, "unknown": True},
                    "diagnostics": [
                        {
                            "type": "cache",
                            "details": {"stable": "abc123def456", "ttl": "5m"},
                        }
                    ],
                },
            },
        ]
        lines = [json.dumps(entry) for entry in [legacy_entry, *new_entries]]
        (project / "t.jsonl").write_text("\n".join(lines) + "\n", encoding="utf-8")

        report = collect(root)
        text = render(report)
        assert secret not in text, "secret leaked"
        assert report["scope"] == "forward-only"
        assert report["historical_header_parity"] is False
        assert report["requests"] == 3, report
        assert report["excluded_undiagnosed"] == 1, report
        assert len(report["routes"]) == 2, report
        claude, codex = report["routes"]
        assert claude["provider"] == "anthropic"
        assert claude["model"] == "claude-sonnet-5-6"
        assert claude["requests"] == 2
        assert claude["prompt_tokens"] == 2000
        assert claude["cache_read_tokens"] == 1550
        assert claude["cache_write_tokens"] == 300
        assert claude["warm_share"] == 0.775
        assert claude["write_share"] == 0.15
        assert claude["stable_key_count"] == 1
        assert claude["ttl"] == {"1h": 1, "5m": 1}
        assert claude["upstreams"] == {"Anthropic": 1}
        assert codex["provider"] == "openai"
        assert codex["requests"] == 1
        assert codex["warm_share"] == 0.8
        assert codex["stable_key_count"] == 1
        assert "authorization" not in text.lower()
        assert "content" not in text.lower()

    with tempfile.TemporaryDirectory() as empty:
        blank = collect(empty)
        assert blank["requests"] == 0
        assert blank["routes"] == []
        assert render(blank)

    print("parity_report: selfcheck ok")
    return 0


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--selfcheck", action="store_true")
    parser.add_argument(
        "root",
        nargs="?",
        default=str(pathlib.Path.home() / ".yi" / "sessions"),
    )
    args = parser.parse_args(argv)
    if args.selfcheck:
        return selfcheck()
    print(render(collect(args.root)))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
