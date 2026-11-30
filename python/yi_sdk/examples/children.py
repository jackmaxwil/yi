import yi_sdk as yi

with yi.session() as s:
    kid = s.run("Summarise the README.", name="reader")
    print(kid.name, s.result("reader", timeout=60).text)
