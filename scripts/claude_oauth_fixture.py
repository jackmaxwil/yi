#!/usr/bin/env python3
"""Check Claude Code OAuth constants against the installed binary and the fixture.

Run by hand, as no test lane has the binary, and it fails without one:
CLAUDE_CODE_BINARY=<path of the claude program> python3 scripts/claude_oauth_fixture.py --check"""

import argparse
import os
import base64
import hashlib
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BINARY = Path(os.environ.get("CLAUDE_CODE_BINARY", ""))
FIXTURE = ROOT / "crates/oauth/tests/fixtures/claude_oauth_2.1.336.json"

VERIFIER = "a" * 43
CHALLENGE = base64.urlsafe_b64encode(
    hashlib.sha256(VERIFIER.encode()).digest()
).rstrip(b"=").decode()

EXPECTED = {
    "provenance": {
        "client": "claude-code",
        "version": "2.1.336",
        "source": "installed binary",
        "captured_at": "2026-12-24",
    },
    "flow": {
        "authorize_url": "https://claude.com/cai/oauth/authorize",
        "token_url": "https://platform.claude.com/v1/oauth/token",
        "redirect_uri": "https://platform.claude.com/oauth/code/callback",
        "client_id": "9d1c250a-e61b-44d9-88ed-5944d1962f5e",
        "login_scopes": (
            "org:create_api_key user:profile user:inference user:sessions:claude_code "
            "user:mcp_servers user:file_upload user:plugins user:privacy_consents:write"
        ),
        "refresh_scopes": (
            "user:profile user:inference user:sessions:claude_code "
            "user:mcp_servers user:file_upload user:plugins"
        ),
        "authorize_query_order": [
            "code",
            "client_id",
            "response_type",
            "redirect_uri",
            "scope",
            "code_challenge",
            "code_challenge_method",
            "state",
            "orgUUID",
            "login_hint",
            "login_method",
        ],
        "authorize_url_example": (
            "https://claude.com/cai/oauth/authorize?code=true"
            "&client_id=9d1c250a-e61b-44d9-88ed-5944d1962f5e"
            "&response_type=code"
            "&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback"
            "&scope=org%3Acreate_api_key+user%3Aprofile+user%3Ainference"
            "+user%3Asessions%3Aclaude_code+user%3Amcp_servers+user%3Afile_upload"
            "+user%3Aplugins+user%3Aprivacy_consents%3Awrite"
            "&code_challenge=challenge&code_challenge_method=S256"
            "&state=our-state&orgUUID=org-1"
            "&login_hint=user%40example.com&login_method=sso"
        ),
        "exchange_body_order": [
            "grant_type",
            "code",
            "redirect_uri",
            "client_id",
            "code_verifier",
            "state",
        ],
        "refresh_body_order": ["grant_type", "refresh_token", "client_id", "scope"],
        "token_headers": [
            ["Content-Type", "application/json"],
            ["User-Agent", "axios/1.15.2"],
            ["Accept", "application/json, text/plain, */*"],
            ["Accept-Encoding", "gzip, compress, deflate, br"],
        ],
    },
    "prompts": {
        "prompt": "Paste code here if prompted > ",
        "empty_line_behavior": "silent_reprompt",
        "refusals": {
            "local_address": (
                "That address only works in a browser on this machine. "
                "Open the sign-in address shown above instead, and paste the code its last page shows."
            ),
            "web_address": (
                "That's a web address, not the code. If it's a sign-in link, open it in your browser. "
                "If the last page shows a code, paste it here."
            ),
            "verification_code": (
                "That looks like a verification code. Enter it in your browser, on the page that asks for it. "
                "If a page then shows a longer code, paste it here."
            ),
            "incomplete": (
                "That doesn't look like the full code. Copy all of it, including the # in the middle."
            ),
        },
    },
    "pkce": {
        "verifier_bytes": 32,
        "state_bytes": 32,
        "encoding": "base64url-nopad",
        "challenge": "S256",
        "example": {"verifier": VERIFIER, "challenge": CHALLENGE},
    },
    "responses": {
        "success": {
            "access_token": "sk-ant-oat01-access",
            "refresh_token": "sk-ant-ort01-refresh",
            "expires_in": 28800,
            "account": {"uuid": "acct-1"},
            "organization": {"uuid": "org-1"},
        },
        "error": {
            "status": 400,
            "body": {
                "error_code": None,
                "error": "invalid_grant",
                "error_description": "Invalid 'code' in request.",
            },
        },
    },
    "deliberate": {
        "accept_encoding_waiver": "gzip",
        "tengu_valiant_quilt": "pinned default claude.com/cai/oauth/authorize",
        "console_login": "out of scope",
        "managed_settings": "yi config plus CLI flags",
    },
}


def binary_strings():
    flow = EXPECTED["flow"]
    prompts = EXPECTED["prompts"]
    items = {
        "authorize_url": flow["authorize_url"],
        "token_url": flow["token_url"],
        "redirect_uri": flow["redirect_uri"],
        "client_id": flow["client_id"],
        "code_challenge_method": flow["authorize_query_order"][6],
        "login_scope:org:create_api_key": "org:create_api_key",
        "login_scope:user:profile": "user:profile",
        "login_scope:user:inference": "user:inference",
        "login_scope:user:sessions:claude_code": "user:sessions:claude_code",
        "login_scope:user:mcp_servers": "user:mcp_servers",
        "login_scope:user:file_upload": "user:file_upload",
        "login_scope:user:plugins": "user:plugins",
        "login_scope:user:privacy_consents:write": "user:privacy_consents:write",
        "token_header:accept": "application/json, text/plain, */*",
        "token_header:user_agent": "axios/1.15.2",
        "token_header:accept_encoding": "gzip, compress, deflate, br",
        "prompt": prompts["prompt"],
        "refusal:local_address": prompts["refusals"]["local_address"],
        "refusal:web_address": prompts["refusals"]["web_address"],
        "refusal:verification_code": prompts["refusals"]["verification_code"],
        "refusal:incomplete": prompts["refusals"]["incomplete"],
    }
    return items


def check_binary():
    ok = True
    if not BINARY.is_file():
        given = os.environ.get("CLAUDE_CODE_BINARY")
        why = f"no file at {given}" if given else "CLAUDE_CODE_BINARY is not set"
        print(f"not ok - {why}: point it at the installed Claude Code program")
        return False
    blob = BINARY.read_bytes()
    for name, text in binary_strings().items():
        present = text.encode("utf-8") in blob
        print(f"{'ok' if present else 'not ok'} - binary substring: {name}")
        ok = ok and present
    return ok


def check_pkce():
    encoded_len = len(VERIFIER)
    expected_len = -(-(EXPECTED["pkce"]["verifier_bytes"] * 4) // 3)
    ok = encoded_len == expected_len
    print(f"{'ok' if ok else 'not ok'} - pkce verifier length {encoded_len} == {expected_len}")
    challenge = base64.urlsafe_b64encode(
        hashlib.sha256(VERIFIER.encode()).digest()
    ).rstrip(b"=").decode()
    ok2 = challenge == EXPECTED["pkce"]["example"]["challenge"]
    print(f"{'ok' if ok2 else 'not ok'} - pkce example challenge matches S256 of verifier")
    return ok and ok2


def check_fixture():
    if not FIXTURE.is_file():
        print(f"not ok - fixture missing: {FIXTURE}")
        return False
    actual = json.loads(FIXTURE.read_text())
    if actual == EXPECTED:
        print("ok - fixture matches expected constants")
        return True
    print("not ok - fixture differs from expected constants")
    for key in sorted(set(actual) | set(EXPECTED)):
        if actual.get(key) != EXPECTED.get(key):
            print(f"  section differs: {key}")
    return False


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    if args.write:
        FIXTURE.parent.mkdir(parents=True, exist_ok=True)
        FIXTURE.write_text(json.dumps(EXPECTED, indent=2) + "\n")
        print(f"ok - wrote {FIXTURE.relative_to(ROOT)}")
        if not args.check:
            return 0
    ok = True
    ok = check_binary() and ok
    ok = check_pkce() and ok
    ok = check_fixture() and ok
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
