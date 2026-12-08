import yi_sdk as yi

# The stand-in model claims it is done, then creates the file the check wants; drop model= to ask a
# real one, and give the command your project's gate (`cargo test`, `just check`).
fix = ["It is done.", {"tool": "bash", "args": {"command": "touch done.txt"}}, "Now it is."]
with yi.testing.faux(replies=fix) as model:
    a = yi.ask("Make the failing test pass.", check="test -f done.txt", model=model)
    if not a:
        print(a.final, a.check)
    print(a.final, a.check.kind, a.check.reprompts)
