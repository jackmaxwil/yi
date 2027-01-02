---
name: configure
description: >
  Change how Yi behaves: permissions, models, standing rules, budgets. Use
  when the user says "always", "never", "stop asking me", "allow this
  command", asks to change a model, a limit or a setting, or asks why Yi
  refused or did something. Do NOT use for a theme (theme), a sign-in
  (login), an MCP server (mcp), a plugin (plugins) or a remembered fact
  (learn).
match_phrases: |
  ask: configure yi | yi config | yi settings | stop asking me
  ask: change the default model | allow this command | .yi/config.json
  ask: change a setting | change my settings | always allow
  ask: set default model | switch default model | remove from config
  ask: change the config | update config | change permissions
  ask: add to allow list | don't ask again | always do it this way
  ask: raise the limit | why did yi refuse | turn off warning
  ask: set reasoning level
near_miss: |
  Redesign the settings page.
  Is the config file valid JSON?
  Configure the router in my house.
  Explain how the default is chosen.
---

# configure

`configure` → what they want → the one place for it → the exact change → check it took

## One place for each wish

| They want | It lives in |
|---|---|
| to be asked less, or more | `permissions.mode` and `permissions.allow` in `~/.yi/config.json` |
| another model, effort, limit or budget | a key in `~/.yi/config.json` |
| Yi to follow this project's way of working | the project's `AGENTS.md` (or `CLAUDE.md`), committed for everyone |
| a reminder, or a refusal, at the moment something happens | a rule in `.yi/rules/` (this project) or `~/.yi/rules/` (everywhere) |
| a procedure Yi can follow when it comes up | a skill (`write-skill`) |
| Yi to remember a fact | a memory (`learn`) |
| a password or key kept safe | `yi secret add <name>`, typed by the user in their terminal |

"Always do X" in a file is a request the model may weigh. A rule with
`mode: gate` refuses the call and shows its text. By default it does that
once and lets an informed second try through; with `gap: 1` it refuses each
time. It matches words, so another spelling gets past it. Tell the user that
when they say "never": what must be impossible needs an access Yi does not
have (a token that cannot push, a protected branch).

## Settings

`~/.yi/config.json` is the only settings file. It is read strictly: an
unknown key is an error that names it, and Yi then starts on the last copy
that worked and says so. `yi debug config` prints the file and the model,
effort and mode it leads to. In the console the
settings page (⌥,) shows every key with its help.

    {
      "models": {"primary": "openrouter/z-ai/glm-5.3", "advisor": null},
      "thinking": "medium",
      "permissions": {
        "mode": "ask",
        "allow": ["bash cargo test*", "bash npm run lint"]
      },
      "check": {"gate": "make check", "gateBudgetS": 600},
      "spend": {"alertUsd": 5, "dayAlertUsd": 25},
      "lanes": {"enabled": false}
    }

| Key | What it does | Unset |
|---|---|---|
| `models.primary` | the model a session starts on, `provider/id` | asked at setup |
| `models.advisor` | the model `advise` asks for a second opinion | the main model |
| `thinking` | how hard it reasons | `medium` |
| `permissions.mode` | `auto` never asks: it works freely in the project, runs commands in a sandbox and refuses what neither covers; `ask` asks before each write or command; `yolo` allows nearly everything, with no sandbox | `auto` |
| `permissions.allow` | in `ask` mode, calls that run unasked, each `TOOL PATTERN` | none |
| `permissions.allowWrite` | folders outside the project it may write: full paths, already there | none |
| `sandbox.egress` | hosts a command reaches unasked in `ask` mode; `auto` reaches any public one | package registries |
| `check.gate` | the one command that judges this project | none |
| `spend.alertUsd` | a notice at each multiple a session spends | none |
| `lanes.enabled` | each session works in its own copy of the repository | on |
| `rlm.maxDepth` | how deep helpers may start helpers | 1 |
| `mcp.enabled` | MCP servers | off |
| `keys` | terminal key bindings, never credentials | built in |

Most apply to the next session. For one run there are flags: `--model`,
`--allow-write DIR`, `--auto`, `--confirm` (that is `ask`), `--yolo`, and
with `yi ask` also `--allow 'bash make *'`.

## Permissions are the user's to loosen

You never edit your own permissions, even when asked to "just allow it".
Work out the entry, say what it lets through, and give it to the user to add
on the settings page or in the file. When a refusal prints the entry that
would have allowed the call, quote that one.

`yi gate '<command>'`, quoted, says how the mode treats a command and why,
without running it. It knows nothing of rules or `permissions.allow`. Make
each pattern as narrow as the need: `bash npm test*` and not `bash npm*`,
since `npm` can also publish. Some things no entry lifts: deleting a home
folder, reading stored credentials. Do not look for a way round; say so.

## Rules

One Markdown file for each rule. The body is what Yi is told, word for word:

    ---
    trigger: git push
    scope: tool:bash
    mode: gate
    gap: 1
    ---
    Do not push from here. Show me the diff and wait.

- `trigger`: plain text to look for, several with commas. Not a pattern, and
  upper and lower case differ.
- `scope`: `tool` (any call, the default), `tool:<name>`, `text` (what is
  said), `result`, `error`.
- `mode`: `remind` (the default) or `gate`, which needs a tool scope.
- `gap`: `once` (the default), or how many of Yi's replies pass before it
  fires again. `after: 3` waits for the third time.
- `paths: src/**`: only calls on those files. A shell command names no file,
  so a rule with `paths` never sees one.

A rule with a mistake in it is skipped with a warning, so test it: cause the
trigger once and watch it act.

A repository's own instruction files count as the user's word only after
they run `yi trust` there. Its `.yi/rules` act at once, trusted or not, so
read both before working in a repository somebody else wrote. `yi trust
list` shows what is trusted; `yi trust revoke` takes it back.

## Why did it do that

| Question | Look |
|---|---|
| Why was this refused? | the refusal's own text, then `yi gate '<command>'` |
| Is my install healthy? | `yi doctor` (`--fix` repairs what is safe) |
| Where does Yi keep things? | `yi debug paths` |
| Why did that skill appear? | its line names the words that matched; `yi debug skills` lists every skill and its file |
| What did this session cost? | `yi stats` |
| What is using the disk? | `yi gc` lists what Yi keeps, `yi gc --fix` removes what nothing uses any more; it also runs by itself each hour. Child branches (`yi/<id>`), lane pools and child trees whose repository is not where it was, Docker images and transcripts are only listed with their sizes: a branch or a tree may be the one copy of a child's work, so ask before deleting one |
| Can I get my files back? | `yi undo` restores what the last turn changed |

Type these as they stand: extra words after `yi` are taken as a question for
the model.

## Report

What changed, in which file, when it takes effect and how to undo it. When
the user has to make the change, give the exact text and the place.
