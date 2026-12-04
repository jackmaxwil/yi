import yi_sdk as yi

a = yi.ask("Plan the migration.")
with yi.session(a.session) as s:        # any later process, by the answer's session id
    s.prompt("Go ahead with step 1.")
with yi.session(last=True) as s:        # the newest session in this directory
    print(s.prompt("And step 2.").session == a.session)
with yi.session("Plan the migration.") as s:   # by the name `yi acp` lists it under
    print(s.prompt("And step 3.").session == a.session)
