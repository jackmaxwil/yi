import yi_sdk as yi

a = yi.ask("Draft the release notes.", name="Release notes")
with yi.session("Release notes") as s:   # a later process finds it by the name it was given
    print(s.prompt("Add the fixes.").session == a.session)
