import yi_sdk as yi

with yi.testing.faux(replies=["Parser refactored.", "Docs updated."]) as model:   # drop model= for a real one
    with yi.session(model=model) as s:
        turn = s.start("Refactor the parser")
        docs = turn.queue("Then update the docs")   # a run of its own, after this one
        print(turn.result().text, docs.result().text)
