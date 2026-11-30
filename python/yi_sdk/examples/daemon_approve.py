import sys
import yi_sdk as yi

if len(sys.argv) != 2:
    sys.exit("usage: daemon_approve.py <daemon socket>")

def touch_only(call):
    return call.tool == "bash" and call.args["command"].startswith("touch ")

# A session this program creates: touch_only judges only the asks of this program's own runs.
with yi.connect(sys.argv[1]).session(cwd=".", approve=touch_only) as s:
    print(s.prompt("run touch notes.txt"))
