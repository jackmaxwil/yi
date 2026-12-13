"""Records the terminal verbs as a paired device sends them, against a real `yi serve`.

Usage: far_terminal.py <yi> <wire-out.jsonl> <types-out.jsonl>. Starts a local `yi relay`, a
`yi serve --relay` on faux/faux-1 that leads its own session with `/bin/sh` as its shell, pairs
a second home with it by its code, and speaks ACP through `yi host connect`: each request, its
reply and the `_yi/pty` frames between. The first file wraps each frame as fixtures/wire does;
the second holds the same frames bare, for crates/types/tests/fixtures/acp/pty.
"""
import base64, json, os, shutil, signal, socket, subprocess, sys, time

yi, wire_out, types_out = sys.argv[1], sys.argv[2], sys.argv[3]
work = '/tmp/yt/rec2842'
shutil.rmtree(work, ignore_errors=True)
port = socket.socket()
port.bind(('127.0.0.1', 0))
url = f'127.0.0.1:{port.getsockname()[1]}'
port.close()
env = {k: v for k, v in os.environ.items() if not k.endswith('_API_KEY')}
env.update(SHELL='/bin/sh', ENV='/dev/null', PS1='$ ')
homes = {}
for name in ('host', 'laptop'):
    homes[name] = dict(env, HOME=f'{work}/{name}')
    os.makedirs(f'{work}/{name}/.yi')
    config = {"relay": {"url": url}, "kernel": {"prewarm": False}}
    open(f'{work}/{name}/.yi/config.json', 'w').write(json.dumps(config))
os.makedirs(f'{work}/repo')
quiet = dict(stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
started = []


def start(args, home, **how):
    child = subprocess.Popen([yi, *args], env=homes[home], start_new_session=True, **how)
    started.append(child)
    return child


def said(args, home):
    out = subprocess.run([yi, *args], env=homes[home], capture_output=True, text=True, timeout=60)
    if out.returncode:
        raise SystemExit(f'yi {" ".join(args)}: {out.stdout}{out.stderr}')
    return out.stdout


lines = []
try:
    start(['relay', url], 'host', **quiet)
    sock = f'{work}/y.sock'
    serve = ['serve', '--socket', sock, '--session-dir', f'{work}/sessions', '--model', 'faux/faux-1', '--relay']
    start(serve, 'host', **quiet)
    for _ in range(200):
        try:
            if 'relay: waiting at' in said(['daemon', 'status', '--socket', sock], 'host'):
                break
        except (SystemExit, OSError):
            pass
        time.sleep(0.1)
    code = said(['daemon', 'pair', '--socket', sock], 'host').split()[2]
    host = said(['host', 'pair', code], 'laptop').removeprefix('Paired with ').split(' (')[0]
    link = start(['host', 'connect', host], 'laptop', stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def read():
        got = link.stdout.readline()
        if not got:
            raise SystemExit('the link closed')
        return got.rstrip('\n')

    def call(id, method, params, keep=True):
        line = json.dumps({"jsonrpc": "2.0", "id": id, "method": method, "params": params}, separators=(',', ':'))
        link.stdin.write(line + '\n')
        link.stdin.flush()
        if keep:
            lines.append(line)
        while True:
            got = read()
            frame = json.loads(got)
            if frame.get('method') == '_yi/pty':
                lines.append(got)
            if frame.get('id') == id:
                if keep:
                    lines.append(got)
                return frame

    def until(done):
        while not any(done(json.loads(line)) for line in lines):
            got = read()
            if json.loads(got).get('method') == '_yi/pty':
                lines.append(got)

    def output(frame, want):
        return frame.get('method') == '_yi/pty' and want in base64.b64decode(frame['params']['data'])

    call('i', 'initialize', {"protocolVersion": 2}, keep=False)
    sid = call('n', 'session/new', {"cwd": f'{work}/repo'}, keep=False)['result']['sessionId']
    tab = {"sessionId": sid, "terminalId": "tab-3"}
    call('p1', '_yi/pty_open', dict(tab, cols=80, rows=24))
    typed = base64.b64encode(b'echo host-$((6*7))\n').decode()
    call('p2', '_yi/pty_input', dict(tab, data=typed))
    until(lambda frame: output(frame, b'host-42'))
    call('p3', '_yi/pty_resize', dict(tab, cols=100, rows=30))
    call('p4', '_yi/pty_open', dict(tab, after=0))
    call('p5', '_yi/pty_input', {"sessionId": sid, "terminalId": "nope", "data": "eA=="})
    call('p6', '_yi/pty_close', tab)
    until(lambda frame: frame.get('method') == '_yi/pty' and frame['params'].get('ended'))
    call('p7', '_yi/pty_open', dict(tab, cols=100, rows=30, after=67))
    call('p8', '_yi/pty_open', dict(tab, cols=100, rows=30))
    call('p9', '_yi/pty_close', tab)
finally:
    for child in started:
        try:
            os.killpg(child.pid, signal.SIGTERM)
        except ProcessLookupError:
            pass
    for child in started:
        try:
            child.wait(20)
        except subprocess.TimeoutExpired:
            os.killpg(child.pid, signal.SIGKILL)
text = '\n'.join(lines).replace(sid, '01a2b0f4-7c1e-7d55-9a41-3f6c2d9e8b10').replace(host, 'phone')
frames = [json.loads(line) for line in text.splitlines()]
open(types_out, 'w').write(text + '\n')
with open(wire_out, 'w') as out:
    for frame in frames:
        way = 'send' if 'method' in frame and 'id' in frame else 'recv'
        out.write(json.dumps({"dir": way, "frame": frame}) + '\n')
print(len(frames), 'frames')
