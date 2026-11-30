import sys
import yi_sdk as yi

if len(sys.argv) != 3:
    sys.exit("usage: daemon_attach.py <daemon socket> <session id or name>")
with yi.connect(sys.argv[1]).session(sys.argv[2]) as s:    # a session a person is in
    s.steer("Keep it under 200 words.")         # nudges the person's run in flight
    for event in s.events():                    # every run's events from now on, anyone's
        if isinstance(event, yi.Text):
            print(event.delta)
        if isinstance(event, yi.AgentEvent.AgentEnd):
            break
