"""Records the terminal verbs against a real `yi serve` on faux/faux-1, its shell `/bin/sh`:
each request, its reply and the `_yi/pty` frames between. Usage: far_terminal.py <yi> <out.jsonl>;
the same lines are crates/types/tests/fixtures/acp/daemon/pty-v1.jsonl."""
import base64, json, os, shutil, socket, subprocess, sys, time
yi, out = sys.argv[1], sys.argv[2]
work = '/tmp/yt/rec2842'
shutil.rmtree(work, ignore_errors=True)
os.makedirs(f'{work}/home/.yi'); os.makedirs(f'{work}/repo')
open(f'{work}/home/.yi/config.json', 'w').write('{"kernel":{"prewarm":false}}')
env = {k: v for k, v in os.environ.items() if not k.endswith('_API_KEY')}
env.update(HOME=f'{work}/home', SHELL='/bin/sh', ENV='/dev/null', PS1='$ ')
daemon = subprocess.Popen([yi, 'serve', '--socket', f'{work}/y.sock', '--session-dir', f'{work}/sessions', '--model', 'faux/faux-1'],
                          env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
lines = []
try:
    for _ in range(100):
        try:
            s = socket.socket(socket.AF_UNIX); s.connect(f'{work}/y.sock'); break
        except OSError:
            time.sleep(0.05)
    s.settimeout(20); f = s.makefile('rw')
    def call(id, method, params, keep=True):
        line = json.dumps({"jsonrpc": "2.0", "id": id, "method": method, "params": params}, separators=(',', ':'))
        f.write(line + '\n'); f.flush()
        if keep: lines.append(line)
        while True:
            got = f.readline().rstrip('\n'); frame = json.loads(got)
            if frame.get('method') == '_yi/pty': lines.append(got)
            if frame.get('id') == id:
                if keep: lines.append(got)
                return frame
    call('i', 'initialize', {"protocolVersion": 2}, keep=False)
    sid = call('n', 'session/new', {"cwd": f'{work}/repo'}, keep=False)['result']['sessionId']
    t = call('p1', '_yi/pty_open', {"sessionId": sid, "cols": 80, "rows": 24})['result']['terminalId']
    call('p2', '_yi/pty_input', {"sessionId": sid, "terminalId": t, "data": base64.b64encode(b'echo host-$((6*7))\n').decode()})
    while not any('_yi/pty"' in l and b'host-42' in base64.b64decode(json.loads(l)['params']['data']) for l in lines):
        got = f.readline().rstrip('\n')
        if json.loads(got).get('method') == '_yi/pty': lines.append(got)
    call('p3', '_yi/pty_resize', {"sessionId": sid, "terminalId": t, "cols": 100, "rows": 30})
    call('p4', '_yi/pty_open', {"sessionId": sid, "terminalId": t, "after": 0})
    call('p5', '_yi/pty_input', {"sessionId": sid, "terminalId": "nope", "data": "eA=="})
    call('p6', '_yi/pty_close', {"sessionId": sid, "terminalId": t})
    got = f.readline().rstrip('\n')
    while json.loads(got).get('method') != '_yi/pty' or not json.loads(got)['params'].get('ended'):
        if json.loads(got).get('method') == '_yi/pty': lines.append(got)
        got = f.readline().rstrip('\n')
    lines.append(got)
finally:
    os.killpg(daemon.pid, 15)
    try: daemon.wait(20)
    except subprocess.TimeoutExpired: os.killpg(daemon.pid, 9)
text = '\n'.join(lines).replace(sid, '01a2b0f4-7c1e-7d55-9a41-3f6c2d9e8b10').replace(work, '/work') + '\n'
open(out, 'w').write(text)
print(len(lines), "lines")
