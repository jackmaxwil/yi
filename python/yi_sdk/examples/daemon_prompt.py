import sys
import yi_sdk as yi

if len(sys.argv) != 3:
    sys.exit("usage: daemon_prompt.py <daemon socket> <session id or name>")
with yi.connect(sys.argv[1]).session(sys.argv[2]) as s:    # a session a person is in
    a = s.prompt("Summarise what changed so far.")  # ends at the record naming this prompt
    print(a, a.final)
