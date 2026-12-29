#!/usr/bin/env python3
"""Run the official Claude Code and Antigravity clients against a local mock and diff what they send
against crates/oauth/data/clients.json and crates/oauth/tests/fixtures/clients.

    client_compat.py --selfcheck        no network: the diff logic against the recorded fixtures
    client_compat.py --live [--update]  download both clients to a temp dir, run, diff, discard

A value that moved (version, beta list, build number) is a `bump`; --update re-records it. A header,
a header position or a call that is new is a `shape` change and fails with its name. Nothing is sent
to Anthropic or Google: the client's base URL is the mock and its proxy is a dead port."""
import copy
import hashlib
import json
import os
import pathlib
import platform
import subprocess
import sys
import tarfile
import tempfile
import threading
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROOT = pathlib.Path(__file__).resolve().parents[1]
DATA = ROOT / "crates/oauth/data/clients.json"
FIXTURES = ROOT / "crates/oauth/tests/fixtures/clients"
NPM = "https://registry.npmjs.org/@anthropic-ai/claude-code"
AGY_MANIFEST = "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/{}.json"
FIRST_PARTY = {"x-claude-1p-request-class", "x-claude-code-prompt-id", "x-claude-code-request-class",
               "x-claude-code-sandy-plover", "x-client-request-id"}
SKIP = {"accept-encoding", "content-length"}
CLAUDE_VALUES = ("user-agent", "anthropic-beta", "x-stainless-runtime-version", "x-stainless-package-version",
                 "anthropic-version", "anthropic-dangerous-direct-browser-access", "x-app",
                 "x-stainless-lang", "x-stainless-retry-count", "x-stainless-runtime", "x-stainless-timeout")
DEAD = "http://127.0.0.1:9"


def load(path):
    return json.loads(pathlib.Path(path).read_text(encoding="utf-8"))


def names(headers, drop=()):
    return [k for k, _ in headers if k.lower() not in SKIP and k.lower() not in drop]


def claude_diff(captured, fixture, gateway_betas):
    """captured: header pairs from the real client on a base-URL mock; fixture: the recorded request."""
    out = []
    want = names(fixture["headers"], FIRST_PARTY)
    got = names(captured, FIRST_PARTY)
    if got != want:
        out.append(("shape", f"claude header names or order changed: {got} != {want}"))
    old = {k.lower(): v for k, v in fixture["headers"]}
    new = {k.lower(): v for k, v in captured}
    for key in CLAUDE_VALUES:
        a, b = old.get(key), new.get(key)
        if key == "anthropic-beta":
            a = ",".join(gateway_betas)
        if key == "user-agent":
            a, b = (a or "").replace("sdk-cli", "cli"), (b or "").replace("sdk-cli", "cli")
        if a != b:
            out.append(("bump", f"claude {key}: {a} -> {b}"))
    return out


def ua_shape(agent):
    head, _, rest = agent.partition(" (")
    keys = [part.split("=")[0] for part in rest.rstrip(")").split("; ")]
    return head.rsplit("/", 1)[0], keys


def ua_field(agent, key):
    for part in agent.partition(" (")[2].rstrip(")").split("; "):
        if part.startswith(key + "="):
            return part.split("=", 1)[1]
    return None


def agy_diff(requests, fixture):
    out = []
    got_paths = [r["path"] for r in requests if "v1internal" in r["path"]]
    want_paths = [r["path"] for r in fixture["requests"] if "v1internal" in r["path"]]
    if got_paths != want_paths:
        out.append(("shape", f"antigravity call sequence changed: {got_paths} != {want_paths}"))
    for got, want in zip((r for r in requests if "v1internal" in r["path"]),
                         (r for r in fixture["requests"] if "v1internal" in r["path"])):
        if names(got["headers"]) != names(want["headers"]):
            out.append(("shape", f"antigravity {got['path']} headers: {names(got['headers'])} != {names(want['headers'])}"))
            continue
        agent_got = dict(got["headers"]).get("User-Agent", "")
        agent_want = dict(want["headers"]).get("User-Agent", "")
        if ua_shape(agent_got) != ua_shape(agent_want):
            out.append(("shape", f"antigravity user agent shape: {agent_got} != {agent_want}"))
        for key in ("cl",):
            if ua_field(agent_got, key) != ua_field(agent_want, key):
                out.append(("bump", f"antigravity {key}: {ua_field(agent_want, key)} -> {ua_field(agent_got, key)}"))
        if agent_got.split(" ")[0] != agent_want.split(" ")[0]:
            out.append(("bump", f"antigravity version: {agent_want.split(' ')[0]} -> {agent_got.split(' ')[0]}"))
    return list(dict.fromkeys(out))


class Mock(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    log = []

    def log_message(self, *args):
        pass

    def handle_any(self):
        n = int(self.headers.get("content-length") or 0)
        body = self.rfile.read(n) if n else b""
        Mock.log.append({"method": self.command, "path": self.path, "http": self.request_version,
                         "headers": [[k, v] for k, v in self.headers.items()], "body": body.decode("utf-8", "replace")})
        path = self.path
        if path.startswith("/v1/messages"):
            events = [("message_start", {"type": "message_start", "message": {"id": "m", "type": "message", "role": "assistant", "model": "x", "content": [], "usage": {"input_tokens": 1, "output_tokens": 1}}}),
                      ("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "text", "text": ""}}),
                      ("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "ok"}}),
                      ("content_block_stop", {"type": "content_block_stop", "index": 0}),
                      ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 1}}),
                      ("message_stop", {"type": "message_stop"})]
            raw = "".join(f"event: {a}\ndata: {json.dumps(b)}\n\n" for a, b in events).encode()
            kind = "text/event-stream"
        else:
            out = {"access_token": "ya29.FAKE", "expires_in": 3599, "token_type": "Bearer"} if path.startswith("/token") else (
                {"currentTier": {"id": "g1-pro-tier"}, "cloudaicompanionProject": "fake-project"} if "loadCodeAssist" in path else {})
            raw, kind = json.dumps(out).encode(), "application/json"
        self.send_response(200)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)

    do_GET = do_POST = handle_any


def serve():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Mock)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def fetch(url, limit=600 * 1024 * 1024):
    with urllib.request.urlopen(url, timeout=120) as response:  # nosemgrep: dynamic-urllib-use-detected Vendor release URLs only.
        data = response.read(limit + 1)
    if len(data) > limit:
        raise RuntimeError(f"{url} is over {limit} bytes")
    return data


def run_claude(work, port):
    meta = json.loads(fetch(NPM + "/latest", 1 << 20))
    plat = {"linux": "linux", "darwin": "darwin"}[sys.platform.replace("linux2", "linux")]
    arch = {"x86_64": "x64", "amd64": "x64", "aarch64": "arm64", "arm64": "arm64"}[platform.machine().lower()]
    pkg = f"claude-code-{plat}-{arch}"
    ver = meta["version"]
    tgz = pathlib.Path(work) / "claude.tgz"
    tgz.write_bytes(fetch(f"https://registry.npmjs.org/@anthropic-ai/{pkg}/-/{pkg}-{ver}.tgz"))
    with tarfile.open(tgz) as tar:
        tar.extractall(work, filter="data")
    binary = pathlib.Path(work) / "package" / "claude"
    binary.chmod(0o755)
    home = pathlib.Path(work) / "home"
    (home / "cfg").mkdir(parents=True)
    env = {"PATH": os.environ["PATH"], "HOME": str(home), "CLAUDE_CONFIG_DIR": str(home / "cfg"),
           "ANTHROPIC_BASE_URL": f"http://127.0.0.1:{port}", "CLAUDE_CODE_OAUTH_TOKEN": "sk-ant-oat01-FAKE",
           "HTTPS_PROXY": DEAD, "HTTP_PROXY": DEAD, "ALL_PROXY": DEAD, "NO_PROXY": "127.0.0.1,localhost",
           "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1", "DISABLE_AUTOUPDATER": "1", "TERM": "dumb"}
    subprocess.run([str(binary), "-p", "Reply with the single word: ok", "--output-format", "text"],
                   cwd=home, env=env, stdin=subprocess.DEVNULL, capture_output=True, timeout=120, check=False)
    return ver


def run_agy(work, port):
    plat = {("linux", "x86_64"): "linux_amd64", ("linux", "aarch64"): "linux_arm64", ("darwin", "arm64"): "darwin_arm64"}[
        (sys.platform, platform.machine().lower())]
    manifest = json.loads(fetch(AGY_MANIFEST.format(plat), 1 << 20))
    data = fetch(manifest["url"])
    if hashlib.sha512(data).hexdigest() != manifest["sha512"]:
        raise RuntimeError("agy tarball sha512 mismatch")
    tgz = pathlib.Path(work) / "agy.tgz"
    tgz.write_bytes(data)
    with tarfile.open(tgz) as tar:
        tar.extractall(work, filter="data")
    binary = next(p for p in pathlib.Path(work).iterdir() if p.is_file() and p.name == "antigravity")
    binary.chmod(0o755)
    home = pathlib.Path(work) / "home"
    home.mkdir(exist_ok=True)
    (home / "adc.json").write_text(json.dumps({"type": "authorized_user", "client_id": "fake.apps.googleusercontent.com",
                                               "client_secret": "fake", "refresh_token": "1//FAKE",
                                               "token_uri": f"http://127.0.0.1:{port}/token"}))
    env = {"PATH": os.environ["PATH"], "HOME": str(home), "NO_COLOR": "1", "AGY_ADC_AUTH": "1",
           "GOOGLE_APPLICATION_CREDENTIALS": str(home / "adc.json"), "CLOUD_CODE_URL": f"http://127.0.0.1:{port}",
           "HTTPS_PROXY": DEAD, "HTTP_PROXY": DEAD, "NO_PROXY": "127.0.0.1,localhost"}
    subprocess.run([str(binary), "-p", "ok", "--print-timeout", "20s"], cwd=home, env=env,
                   stdin=subprocess.DEVNULL, capture_output=True, timeout=90, check=False)
    return manifest["version"]


def apply_bumps(captured_claude, captured_agy, data, claude_fixture, agy_fixture):
    new = {k.lower(): v for k, v in captured_claude}
    data["claude_code"]["betas_gateway"] = new["anthropic-beta"].split(",")
    data["claude_code"]["version"] = new["user-agent"].split("/")[1].split(" ")[0]
    data["claude_code"]["stainless_runtime_version"] = new["x-stainless-runtime-version"]
    data["claude_code"]["stainless_package"] = new["x-stainless-package-version"]
    for pair in claude_fixture["headers"]:
        if pair[0].lower() in CLAUDE_VALUES and pair[0].lower() not in ("anthropic-beta",) and pair[0].lower() in new:
            pair[1] = new[pair[0].lower()]
    claude_fixture["version"] = data["claude_code"]["version"]
    first = next(r for r in captured_agy if "loadCodeAssist" in r["path"])
    agent = dict(first["headers"])["User-Agent"]
    data["antigravity"]["version"] = agent.split(" ")[0].split("/")[-1]
    data["antigravity"]["cl"] = ua_field(agent, "cl")
    agy_fixture["version"] = data["antigravity"]["version"]
    for request in agy_fixture["requests"]:
        for pair in request["headers"]:
            if pair[0] == "User-Agent" and pair[1].startswith("antigravity/"):
                pair[1] = agent
    return data


def live(update, only=None):
    server = serve()
    port = server.server_address[1]
    results = {}
    with tempfile.TemporaryDirectory(prefix="yi-client-compat-") as work:
        for name, runner in (("claude", run_claude), ("agy", run_agy)):
            if only and name != only:
                continue
            sub = pathlib.Path(work) / name
            sub.mkdir()
            Mock.log.clear()
            version = runner(sub, port)
            results[name] = (version, list(Mock.log))
    claude_fixture = latest("claude_code_*.json")
    agy_fixture = latest("antigravity_*.json")
    claude_req = next((r for r in results.get("claude", (None, []))[1] if r["path"].startswith("/v1/messages")), None)
    problems = []
    if "claude" in results:
        if claude_req is None:
            problems.append(("claude", "shape", "claude sent no /v1/messages request to the mock"))
        else:
            problems += [("claude", *p) for p in claude_diff(claude_req["headers"], claude_fixture, load(DATA)["claude_code"]["betas_gateway"])]
    if "agy" in results:
        if not any("loadCodeAssist" in r["path"] for r in results["agy"][1]):
            problems.append(("agy", "shape", "agy sent no Cloud Code request to the mock"))
        else:
            problems += [("agy", *p) for p in agy_diff(results["agy"][1], agy_fixture)]
    for client, level, message in problems:
        print(f"client_compat: {client}: {level}: {message}")
    shape = [p for p in problems if p[1] == "shape"]
    if shape:
        return 1
    if problems and update:
        data = apply_bumps(claude_req["headers"], results["agy"][1], load(DATA), claude_fixture, agy_fixture)
        DATA.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
        for fixture, stem in ((claude_fixture, "claude_code"), (agy_fixture, "antigravity")):
            (FIXTURES / f"{stem}_{fixture['version']}.json").write_text(json.dumps(fixture, indent=1) + "\n", encoding="utf-8")
        print("client_compat: re-recorded the moved values; review the diff and run the tests")
        return 0
    if problems:
        return 1
    verdict = ", ".join(f"{name} {results[name][0]}" for name in ("claude", "agy") if name in results)
    print(f"client_compat: ok ({verdict})")
    return 0
    return 0


def latest(pattern):
    def version(path):
        return [int(n) for n in path.stem.rsplit("_", 1)[-1].split(".") if n.isdigit()]

    return load(max(FIXTURES.glob(pattern), key=version))


def selfcheck():
    claude = latest("claude_code_*.json")
    agy = latest("antigravity_*.json")
    gateway = load(DATA)["claude_code"]["betas_gateway"]
    base = [[k, ",".join(gateway) if k == "anthropic-beta" else v] for k, v in claude["headers"] if k.lower() not in FIRST_PARTY]
    assert claude_diff(base, claude, gateway) == [], claude_diff(base, claude, gateway)
    assert agy_diff(agy["requests"], agy) == []
    bumped = [[k, v.replace(claude["version"], "2.1.999") if k == "User-Agent" else v] for k, v in base]
    assert [p[0] for p in claude_diff(bumped, claude, gateway)] == ["bump"], claude_diff(bumped, claude, gateway)
    assert claude_diff(list(reversed(base)), claude, gateway)[0][0] == "shape"
    assert claude_diff([pair for pair in base if pair[0] != "x-app"], claude, gateway)[0][0] == "shape"
    betas = [[k, v + ",new-beta-2099-01-01" if k == "anthropic-beta" else v] for k, v in base]
    assert [p[0] for p in claude_diff(betas, claude, gateway)] == ["bump"]
    moved = copy.deepcopy(agy)
    for request in moved["requests"]:
        for pair in request["headers"]:
            if pair[0] == "User-Agent" and "cl=" in pair[1]:
                current = ua_field(pair[1], "cl")
                pair[1] = pair[1].replace(f"cl={current}", "cl=1")
    assert [p[0] for p in agy_diff(moved["requests"], agy)] == ["bump"], agy_diff(moved["requests"], agy)
    fewer = copy.deepcopy(agy)
    fewer["requests"] = [r for r in fewer["requests"] if "fetchAdminControls" not in r["path"]]
    assert agy_diff(fewer["requests"], agy)[0][0] == "shape"
    print("client_compat: selfcheck ok")
    return 0


def main():
    args = sys.argv[1:]
    if "--selfcheck" in args:
        return selfcheck()
    only = None
    if "--only" in args:
        at = args.index("--only")
        value = args[at + 1] if at + 1 < len(args) else ""
        if value not in ("claude", "agy"):
            print("usage: client_compat.py --live [--update] [--only claude|agy]", file=sys.stderr)
            return 2
        only = value
    if "--live" in args:
        if only and "--update" in args:
            print("client_compat: --update needs both clients", file=sys.stderr)
            return 2
        return live("--update" in args, only)
    print("usage: client_compat.py --selfcheck | --live [--update] [--only claude|agy]", file=sys.stderr)
    return 2


if __name__ == "__main__":
    raise SystemExit(main())
