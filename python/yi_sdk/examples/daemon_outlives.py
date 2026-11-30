import sys
import yi_sdk as yi

if len(sys.argv) != 2:
    sys.exit("usage: daemon_outlives.py <daemon socket>")
s = yi.connect(sys.argv[1]).session(cwd=".")    # a new session here, held by the daemon
s.start("Triage the issues opened since yesterday.")
s.close()                                       # leaves; the run goes on without this script
print(s.id)
