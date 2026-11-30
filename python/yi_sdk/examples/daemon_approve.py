import sys
import yi_sdk as yi

def touch_only(call):
    return call.tool == "bash" and call.args["command"].startswith("touch ")

with yi.connect().session(sys.argv[1], approve=touch_only) as s:
    print(s.prompt("run touch notes.txt"))
