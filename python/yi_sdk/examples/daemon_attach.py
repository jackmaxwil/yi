import sys
import yi_sdk as yi

with yi.connect().session(sys.argv[1]) as s:    # a session a person is in, by id or listed name
    s.steer("Keep it under 200 words.")         # reaches the run in flight
    for event in s.events():                    # every run's events from now on, anyone's
        if isinstance(event, yi.Text):
            print(event.delta)
        if isinstance(event, yi.AgentEvent.AgentEnd):
            break
