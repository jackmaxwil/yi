# A second opinion

Yi can ask another model what it thinks before it commits to something that is hard to undo: a plan
of several steps, a design, a proposal, or a third try at the same failure. The other model reads
what you typed, Yi's latest work, the changes and the code, looks further for itself, and answers
once. It never edits anything, and it cannot give permission in your place.

**Ask for one yourself.** The question is optional; without one it judges the latest work.

```text
/advise
/advise is one table per tenant the right split?
```

The answer shows in the chat as a card. Yi reads it and decides whether to answer it, act on it or
leave it, and says which. Asked while Yi is working, the card shows at Yi's next step. Stop ends the
ask (Esc twice in the terminal), and Yi does not start on its own.

**Choose who answers.** A different model from your main one gives the most independent opinion.
With none named, your main model answers, and the card says so.

```json
{
  "model": "openrouter/<main model>",
  "models": { "advisor": "openrouter/<advisor model>" },
  "advisor": { "thinking": "high" }
}
```

`yi models recommend --role advisor` ranks models for it from OpenRouter's benchmarks, after
`yi models refresh` has fetched them once.

**Tell it what to look for.** A file named `ADVISOR.md` in the directory you run Yi from is added to
the advisor's instructions once it is committed or you have trusted it with `yi trust`:

```markdown
Say so when a plan changes anything outside `crates/parser/`, or adds a dependency.
```

A file that is neither is not read, and the answer says so.

Each answer names the model, how long it took, what it cost, and an address where Yi can read
everything the advisor looked at.

Design: [YI_DESIGN.md §16](../YI_DESIGN.md).
