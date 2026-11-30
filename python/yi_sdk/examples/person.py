import yi_sdk as yi

question = {"question": "Which driver?", "options": [{"label": "postgres"}, {"label": "sqlite"}]}
with yi.testing.faux(replies=[{"tool": "ask_user", "args": question}, "Using postgres."]) as model:
    a = yi.ask("Upgrade the database driver.", model=model, on_ask=lambda ask: ask.options[0].label)
print(a)
