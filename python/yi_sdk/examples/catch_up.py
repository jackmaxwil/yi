import itertools

import yi_sdk as yi

with yi.session() as s:
    a = s.prompt("Summarize the README")
    seen = [stored.id for stored in itertools.islice(s.events(since=0), 2)]   # an entry id is the cursor
with yi.session(a.session) as s:                # a later process catching up
    after = next(s.events(since=seen[0]))       # the entries after the cursor, then each one as it commits
    print(after.id == seen[1], type(after.entry).__name__)
