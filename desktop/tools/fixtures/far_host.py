#!/usr/bin/env python3
"""Records what a far client asks to fill Logs, Containers and Daemons, against a real `yi serve`.

Usage: far_host.py WORK (keep it short: the sockets live there). Two servers, each in its own
home whose `.yi/daemon.worker.log` is made here (1,400 lines, 71,652 bytes, so the first read is cut at
the 65,536-byte tail cap):

- far-host.jsonl: PATH holds a `docker` that lists 501 containers (one past the 500 cap) and a
  `launchctl` that lists one running, one stopped and one failed Yi service beside two services
  that are not Yi's. The shims print what the real programs print (`docker ps --format
  '{{json .}}'`, `launchctl list`); the server, resolver and wire are the real ones.
- far-host-bare.jsonl: PATH holds a `docker` that says its daemon is not running (the one case a
  Mac with Docker Desktop installed can record), and a `launchctl` that lists no Yi service.

One connection each: `session/new`, `_yi/read` of `log://worker` (the tail), then three pages as
the phone follows the log while the file grows (a half line appended, then its rest, then
nothing), then the file replaced by a shorter one and a read past its end, `docker://containers` and `service://yi`. Every frame both ways goes to
fixtures/wire/<name>.jsonl, the paths replaced as that folder's README says.
"""
import json, os, shutil, stat, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/journeys/daily"))
import run as daily  # noqa: E402

PAGE = 65_536
LOG = "".join(
    (
        f'{{"level":"info","msg":"worker line {n:04}","peer":"192.0.2.{n % 250}"}}\n'
        if n % 3 == 0
        else f"warning: slow upload n={n:04} retry-after=41 é\n"
    )
    for n in range(1_400)
)
FIRST = "error: disk almost full: 91% used\nlast good line\nhalf a li"
REST = "ne, then the rest\n"
# The fields the host asks `docker ps` for (no labels: a Compose label can name a private path).
PS = [
    '{"ID":"a1b2c3d4e5f6","Names":"atlas-api","Image":"atlas/api:rate-limit","State":"running","Status":"Up 14 minutes (healthy)","Ports":"0.0.0.0:8080->8080/tcp, [::]:8080->8080/tcp"}',
    '{"ID":"c3d4e5f6a1b2","Names":"registry","Image":"registry:2","State":"exited","Status":"Exited (137) 2 hours ago","Ports":""}',
] + [
    f'{{"ID":"{n:012x}","Names":"b-{n:03}","Image":"busybox","State":"running","Status":"Up 3d","Ports":""}}'
    for n in range(499)
]
# 500 of the 501 rows fit the host's 51,200-byte list cap, so the count cap is the one that cuts.
assert len("\n".join(PS[:500])) <= 51_200
LAUNCHCTL = [
    "PID\tStatus\tLabel",
    "412\t0\tcom.yi.daemon",
    "-\t0\tyi.backup",
    "-\t78\tyi.forge-runner",
    "-\t0\tcom.apple.progressd",
    "977\t0\tcom.docker.helper",
]


def shim(dir, name, lines):
    dir.mkdir(parents=True, exist_ok=True)
    path = dir / name
    path.write_text("#!/bin/sh\ncat <<'EOF'\n" + "\n".join(lines) + "\nEOF\n")
    path.chmod(path.stat().st_mode | stat.S_IEXEC)


def read(wire, session, address, offset=None, limit=None):
    params = {"sessionId": session, "address": address}
    if offset is not None:
        params |= {"offset": offset, "limit": limit}
    n = wire.send("_yi/read", params)
    answer = wire.until(lambda f: f.get("id") == n and "method" not in f)
    return answer.get("result", answer.get("error"))


def record(work, name, path):
    home = work / name / "home"
    (home / ".yi").mkdir(parents=True)
    (home / ".yi/config.json").write_text(json.dumps({"lanes": {"enabled": False}}))
    worker = home / ".yi/daemon.worker.log"
    worker.write_text(LOG)
    folder = work / name / "project"
    folder.mkdir()
    yi = Path(shutil.which("yi")).parent
    os.environ["PATH"] = ":".join(path + [str(yi), "/usr/bin", "/bin"])
    server = daily.serve(work / name, home, home / "yi.sock", ["--confirm"])
    log = []
    try:
        wire = daily.Wire.__new__(daily.Wire)
        frame, send = daily.Wire.frame, daily.Wire.send

        def logged_frame(deadline):
            got = frame(wire, deadline)
            log.append({"dir": "recv", "frame": got})
            return got

        def logged_send(method, params):
            n = send(wire, method, params)
            log.append({"dir": "send", "frame": {"jsonrpc": "2.0", "id": n, "method": method, "params": params}})
            return n

        wire.frame, wire.send = logged_frame, logged_send
        wire.__init__(home / "yi.sock")
        session = wire.request("session/new", {"cwd": str(folder), "mcpServers": []})["sessionId"]
        size = len(LOG.encode())
        read(wire, session, "log://worker")
        with worker.open("a") as file:
            file.write(FIRST)
        size += len(FIRST.encode())
        read(wire, session, "log://worker", size - len(FIRST.encode()) + 1, PAGE)
        with worker.open("a") as file:
            file.write(REST)
        read(wire, session, "log://worker", size + 1, PAGE)
        size += len(REST.encode())
        read(wire, session, "log://worker", size + 1, PAGE)
        # The log is replaced by a shorter one: a read past its end says it restarted.
        worker.write_text("fresh\n")
        read(wire, session, "log://worker", size + 2, PAGE)
        read(wire, session, "docker://containers")
        read(wire, session, "service://yi")
        wire.close()
    finally:
        daily.harness.stop_server(server)
    text = "\n".join(json.dumps(line, ensure_ascii=False) for line in log) + "\n"
    text = text.replace(str(folder), "$PROJECT").replace(str(home), "$HOME")
    (ROOT / f"fixtures/wire/{name}.jsonl").write_text(text)


def main():
    work = Path(sys.argv[1])
    if work.exists():
        shutil.rmtree(work)
    work.mkdir(parents=True)
    shims = work / "bin"
    shim(shims, "docker", PS)
    shim(shims, "launchctl", LAUNCHCTL)
    record(work, "far-host", [str(shims)])
    bare = work / "bare"
    shim(bare, "launchctl", LAUNCHCTL[:1] + LAUNCHCTL[4:5])
    down = bare / "docker"
    down.write_text("#!/bin/sh\necho 'Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?' >&2\nexit 1\n")
    down.chmod(down.stat().st_mode | stat.S_IEXEC)
    record(work, "far-host-bare", [str(bare)])


main()
