# The advisor

## Advisor

The advisor is a second model that watches the first. It reads a digest of the session's work and
may leave one piece of advice per review, such as "that edit does not match what you were asked".
It is off until you name a model for it, and it never edits anything.

**1. Pick a model.** A different model from your main one gives the most independent second
opinion. `yi models recommend` ranks models per role from OpenRouter's benchmarks:

```bash
yi models refresh                     # fetch the benchmark snapshot once
yi models recommend --role advisor    # high, medium and low picks
```

**2. Name it in `~/.yi/config.json`.**

```json
{
  "model": "openrouter/<main model>",
  "models": { "advisor": "openrouter/<advisor model>" }
}
```

**3. Optionally, tell it what to look for.** A file named `ADVISOR.md` in the directory you run
Yi from is added to the advisor's instructions: the conventions, risks and scope limits you want it to hold
the agent to.

```markdown
Flag any change outside `crates/parser/`. Warn on a new dependency. Hold a push to `main`.
```

How it behaves:

- **When it reviews.** When a plan changes and when the session compacts. Each review is a
  fresh session that sees a digest of the work since the last review, not the whole transcript.
- **What it can say.** One piece of advice per review, as a `note`, a `warn` or a `hold`, about a
  `correction`, `risk`, `scope` or `stop`. A note or warn arrives in the session as a message,
  between turns or in the middle of one. A `hold` makes the tool or path it names ask you before
  it runs, for an hour; with no one to ask, as in `yi ask`, it becomes a warn.
- **Keeping advice.** `/advisor` lists the advice you can keep, and `/advisor promote <id>` saves
  one as a rule in `.yi/rules/`, so it applies to every later session in the repository. Nothing
  else the advisor says is stored.

Design: [YI_DESIGN.md §16](../YI_DESIGN.md).
