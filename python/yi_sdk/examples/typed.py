from dataclasses import dataclass

import yi_sdk as yi


@dataclass
class Risk:
    file: str
    line: int
    why: str


with yi.testing.faux(replies=['[{"file": "src/parse.rs", "line": 88, "why": "unchecked index"}]']) as model:
    for r in yi.ask("List the three riskiest functions.", schema=list[Risk], model=model).value:
        print(r.file, r.line, r.why)
