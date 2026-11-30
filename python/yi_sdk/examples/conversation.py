import yi_sdk as yi

with yi.session() as s:
    s.prompt("Read the auth module.")
    print(s.prompt("Now add rate limiting."))
