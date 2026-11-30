import dataclasses

import yi_sdk as yi


@dataclasses.dataclass
class Risk:
    file: str
    line: int


# The stand-in model's scripted reply; drop model= to ask a real one.
with yi.testing.faux(replies=['[{"file": "src/auth.rs", "line": 41}]']) as model:
    with yi.session(model=model) as s:
        for r in s.prompt("List the riskiest functions.", schema=list[Risk]).require().value:
            print(r.file, r.line)
        print(s.stats().total_tokens)
