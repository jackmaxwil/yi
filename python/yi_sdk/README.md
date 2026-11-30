# yi-sdk

Drive the Yi coding agent from Python: `yi_sdk.ask`, `run`, `session`, `prompt`, `Answer`. Standard library only,
Python 3.11 or newer. It needs the `yi` binary (on `PATH`, `YI_BIN`, or `Yi(bin=...)`).

```python
import yi_sdk as yi
print(yi.ask("What does this repository do?"))
```

Install, stability promise and the full surface: `docs/sdk.md` in the Yi repository.
