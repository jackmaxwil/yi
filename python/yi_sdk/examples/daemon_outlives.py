import yi_sdk as yi

s = yi.connect().session()                  # a new session in this directory, held by the daemon
s.start("Triage the issues opened since yesterday.")
s.close()                                   # leaves; the run goes on without this script
print(s.id)
