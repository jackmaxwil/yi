---
name: write-skill
description: >
  Write, fix or install a skill Yi loads when it is needed. Use when the
  user wants to teach Yi a procedure, turn something done here into a
  reusable skill, repair one that never fires or fires too often, or find
  and vet one somebody else wrote. Do NOT use for a single fact (learn), a
  one-line rule or a setting (configure).
trigger: write a skill, create a skill, make a skill, into a skill, find a skill, install a skill, is there a skill, SKILL.md
match_phrases: |
  action.author-skill: teach yi how to | make this a skill | is there a skill for
---

# write-skill

`write-skill` → is a skill the right thing → what goes wrong without it → write little → trust → test with and without

## Is it a skill?

A skill is a procedure for a kind of task that comes back, holding something
Yi would otherwise get wrong. One fact is a memory. A line that applies
everywhere in a project belongs in `AGENTS.md`. Something that must never
happen is a rule. General advice Yi already follows ("write clean code") is
nothing: it costs attention and changes no result.

Look first: `yi debug skills` lists what is installed, and extending one
that nearly fits beats adding a neighbour that competes with it.

## See it fail first

Take two or three real tasks the skill is for and do them, or have a child
do them, without it. Write down what went wrong: the wrong command, the
missed step, the thing it had to be told. Those lines are the skill. When
the user wants something from this session kept, the corrections they made
are the material: `grep` `history://self` for them.

If nothing went wrong, say so. There is no skill to write.

## Where, and the shape

- `.yi/skills/<name>/SKILL.md` in a repository: for that project, committed.
- `~/.yi/skills/<name>/SKILL.md`: for this user everywhere.

Folders under `.claude/skills` and `.agents/skills` are read too: a
repository's always, the home folder's only when `skills.global` in
`~/.yi/config.json` names the skill. `~/.yi/skills/yi` is Yi's own and is
replaced at each update, so never put one there.

    ---
    name: release-notes
    description: >
      Write release notes from merged pull requests, in our format. Use
      when the user asks for a changelog or is about to tag a version. Do
      NOT use for commit messages.
    trigger: release notes, changelog
    match_phrases: |
      action.release: what changed since | cut a release
    ---

    # release-notes

    `release-notes` → list what merged → group by who notices → write → check links

    ## Gather
    ...

- **description** is all Yi sees until it opens the file, and in the list
  only about the first 60 characters: begin with what it does. Then when to
  use it, in the words a user would type, then the nearest case it is not
  for.
- **trigger** is text that, anywhere in the user's message, points Yi at the
  skill. Capitals do not matter and parts of words count, so `open a pr`
  also fires on "open a project". Choose phrases that mean this and little
  else: `changelog`, not `write`. Two skills at most are pointed at a message.
- **match_phrases** are looser wordings, each line a label and phrases
  between bars. They count only when `skills.routing` is `preview` or `auto`.
- `within: <path>` lists the skill only in a repository that has that path.

## Writing it

- Short. One screen, two at most. Each line has to change what Yi does; take
  it out and ask what would go wrong.
- Say what to do, in order, then how to tell it worked, then what to do when
  it did not. Give the reason for a rule that looks odd, so it bends
  sensibly in a case you did not foresee.
- Exact commands that you have run, with their real output shape. A command
  written from memory is a guess that every later session will trust.
- One real example instead of three descriptions of one.
- Judgement stays judgement ("pick the reader's three biggest changes").
  Only a step that is fragile, or that must be the same each time, gets a
  fixed script.
- Long reference, templates and scripts go in files beside `SKILL.md`, named
  in it with when to open them:
  `read("yi://skills/<name>/format.md")`.
- No keys, tokens, or addresses that belong to one person.

## Trust, then test

Yi lists a new skill at the next session and opens it when it is pointed
there. Putting its text in front of Yi unasked, which `skills.routing`
`preview` and `auto` do, also takes the user's word: they read it, then run
`yi trust skill <name>`. Any edit needs that again, and
`yi trust revoke-skill <name>` takes it back.

1. Does it appear when it should? Try three messages it is for and three
   near misses, in a scratch copy of the project. Each is a real run, so cap
   it; a hit prints the skill's address:

        yi ask --here --tokens 20000 --json "cut the changelog" | grep -o 'yi://skills/[a-z-]*'

   `yi debug skills` shows whether it is listed at all, and from which file.
2. Does it help? Run the tasks that failed before, each in a fresh child:
   once plain, once told to read the skill. Compare the results, not how
   confident they sound.
3. Cut what made no difference, and run it once more.

No better than without: delete it. That is common, and cheaper than keeping
it.

## Somebody else's skill

A skill is instructions Yi will follow with this user's permissions, so read
one as you would a program from a stranger, before it is installed:

- every file in it, scripts included, not only `SKILL.md`
- anything it downloads, sends, deletes, or runs without saying so
- text telling the agent to hide something, skip a check or widen its access
- who wrote it, when it last changed, and its licence

Search the web or the user's own forge for candidates, prefer the project
that makes the tool, and pin the version you read. Copy it in, say what you
removed, and translate what does not exist here: another agent's tool names
do nothing in Yi. Often the better result is a short skill of your own with
the two good ideas in it.

## When it goes wrong

- It never fires: the description says what it is but not when. Add the
  words the user really typed.
- It fires on everything: a trigger is too common. Cut it, and name the case
  it is not for.
- It is read and ignored: too long, or it argues with the project's own
  instructions. Shorten it, or fix the conflict.
- It worked once: a command in it moved. Run them all again.

## Report

Where it is, the line Yi will see in its list, what changed with and without
it, and the `yi trust skill` command when their routing uses it.
