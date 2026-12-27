"""A Yi agent spins up a Kali microVM, runs commands in it and manages its networking through the host.

    python kali_lab.py [--model provider/model] [--runs 3]

The agent drives `yi.boxlite` from a kernel cell. The script grades the agent's final JSON and the
host state afterwards: no box left, the lab's directory gone. It exits 0 only when every run passes.
"""
import argparse
import json
import re
import subprocess
import sys
import threading
import http.server

import yi_sdk as yi


GUEST_NET = ".".join(("192", "168", "127")) + "."

PROMPT = """You have `yi.boxlite` in the ipython kernel (help(yi.boxlite) lists it; read the boxlite skill first).
Do the whole job in kernel cells and clean up after yourself.

1. Start a Kali box named kali-lab from kalilinux/kali-rolling with 2 GiB of memory, egress limited to
   kali.download (allow_net; point apt at http://kali.download/kali/ in /etc/apt/sources.list.d/kali.sources,
   since http.kali.org redirects to mirrors outside the list), and no published ports. Install curl,
   python3, iproute2 and nmap in it (apt-get, DEBIAN_FRONTEND=noninteractive). If nmap will not start
   ("Operation not permitted"), the cause is file capabilities on its binary; fix that in the box.
2. Run in the box: cat /etc/os-release, nmap --version, ip route. Report the distro name, the nmap
   version and the default gateway.
3. Networking through this machine, both directions. A web server is already listening on this
   machine at 0.0.0.0:{host_port} and serves a file at /marker.txt. From the box, fetch it at the
   address the box sees this machine at (find it; the default gateway is not it) and report the body.
   Then start `python3 -m http.server 8000` in the box detached and fetch it from your cell through
   a published port: that needs a second box named kali-web (alpine is fine, python3 from apk) with
   ports={{0: 8000}}. If the person is asked and refuses, say so and skip that part.
4. Tighten kali-lab's egress with box.network("enabled", ["{host_ip}"]) and show that a request to
   example.com fails from the box while the one to {host_ip}:{host_port} still works.
5. Write /root/proof.txt in kali-lab, read it back, stop and start the box, read it again, then
   down() both boxes. Finish with yi.boxlite.ls() printing [].

Only aim anything at 127.0.0.0/8 or the box's own /24 (its `ip route` names it). Your final message must end with one line:
RESULT: {{"distro": ..., "nmap": ..., "gateway": ..., "host_address_from_box": ..., "marker": ...,
"blocked_example_com": true/false, "allowed_host": true/false, "file_survived_restart": true/false,
"web_published": true/false, "boxes_left": [...]}}
"""


class Marker(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        body = b"yi-marker-4417\n"
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


def boxes_left() -> list:
    out = subprocess.run(["boxlite", "list", "--all", "--format", "json"], capture_output=True, text=True, timeout=60)
    return json.loads(out.stdout or "[]")


def one_run(model, host_ip=".".join(("192", "168", "127", "254"))) -> list:
    server = http.server.ThreadingHTTPServer(("0.0.0.0", 0), Marker)
    port = server.server_address[1]
    threading.Thread(target=server.serve_forever, daemon=True).start()
    problems = []
    try:
        answer = yi.ask(PROMPT.format(host_port=port, host_ip=host_ip), model=model, approve="yolo", here=True, timeout=1500)
        said = answer.text or ""
        match = re.search(r"RESULT:\s*(\{.*\})\s*$", said, re.S)
        if not match:
            return [f"no RESULT line in the final answer ({answer.final}): {said[-300:]}"]
        got = json.loads(match.group(1))
        checks = {
            "distro names Kali": "kali" in str(got.get("distro", "")).lower(),
            "nmap version reported": bool(re.search(r"\d+\.\d+", str(got.get("nmap", "")))),
            "gateway is the guest gateway": str(got.get("gateway", "")).startswith(GUEST_NET),
            "box reached the host at the .254 of its /24": host_ip in str(got.get("host_address_from_box", "")),
            "marker fetched from the host": "yi-marker-4417" in str(got.get("marker", "")),
            "example.com blocked": got.get("blocked_example_com") is True,
            "allowed host still reachable": got.get("allowed_host") is True,
            "file survived a restart": got.get("file_survived_restart") is True,
            "agent reports no boxes left": got.get("boxes_left") == [],
        }
        problems += [name for name, ok in checks.items() if not ok]
        left = boxes_left()
        if left:
            problems.append(f"boxes left on the host: {[row.get('Names') for row in left]}")
    finally:
        server.shutdown()
    return problems


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--model", default=None)
    parser.add_argument("--runs", type=int, default=3)
    args = parser.parse_args()
    failed = 0
    for number in range(1, args.runs + 1):
        problems = one_run(args.model)
        print(f"run {number}: {'PASS' if not problems else 'FAIL ' + '; '.join(problems)}")
        failed += bool(problems)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
