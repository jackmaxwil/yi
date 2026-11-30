import sys
import yi_sdk as yi

if len(sys.argv) != 2:
    sys.exit("usage: daemon_list.py <daemon socket>")
for row in yi.connect(sys.argv[1]).sessions():  # a running `yi serve`; yi-sdk never starts one
    print(row.state, row.attached, row.cwd)
