# Yi documentation

Start with the [README](../README.md) for what Yi is and how to install it. Each page below answers
one question and links to the next.

## Get started

| page | read it to |
|---|---|
| [Your first session](start/first-session.md) | install, sign in, ask, review what changed and undo it, in ten minutes |
| [Sign in](start/sign-in.md) | pick a provider by how you pay: an API key, a subscription, your own server or this Mac |
| [Yi Desktop](start/desktop.md) | build and install the Mac app, and find your way around its panes |

## Guides

| page | read it to |
|---|---|
| [How Yi works](guide/how-yi-works.md) | understand the kernel, plans with contracts, and subagents |
| [Recipes and supervisors](guide/recipes-and-supervisors.md) | hand Yi a whole job, or a large one split by area |
| [Lanes](guide/lanes.md) | see how each session gets its own worktree, and how work lands |
| [Run models locally](guide/local-models.md) | serve a model on this Mac with Splash, llama.cpp or MLX |
| [Customize](guide/customize.md) | themes, tool card colours, the draft rewriter, suggestions and keys |
| [A second opinion](guide/advisor.md) | have another model judge a plan or a design before it is built |
| [Memory](guide/memory.md) | keep notes that outlive a session |
| [MCP servers](guide/mcp.md) | reach MCP servers from the shell or a cell |
| [Claude Code](guide/claude-code.md) | carry over Claude Code memories, skills and hooks |
| [Automate](guide/automate.md) | script Yi with `yi ask`, embed it with `yi rpc`, drive it over ACP |
| [Session files](guide/sessions.md) | read the Pi v4 JSONL files sessions are saved in |
| [Troubleshooting](guide/troubleshooting.md) | find what a refusal or an error means and what fixes it |

## Reference

These pages are rendered from the tables the binary reads, and a check fails when one falls behind.

| page | holds |
|---|---|
| [Command line](reference/cli.md) | every verb and flag |
| [Configuration](reference/config.md) | every `~/.yi/config.json` key, and the composer's key actions |
| [Slash commands](reference/slash-commands.md) | every `/` command in a chat |
| [Console keys](reference/keys.md) | the console's keys and chords |
| [Plugins](reference/plugins.md) | every pinned program and how it installs |

## Build on Yi

| page | read it to |
|---|---|
| [yi-sdk](sdk.md) | drive Yi from Python: answers, conversations, children, tools, plans |
| [Automate](guide/automate.md#use-yi-with-acp) | speak ACP v2 to `yi acp` or `yi serve` |
| [Session files](guide/sessions.md) | read or write the session format |

## For contributors

[CONTRIBUTING.md](../CONTRIBUTING.md) is how work comes in. [YI_DESIGN.md](YI_DESIGN.md) is the
design, [ARCHITECTURE.md](ARCHITECTURE.md) the feature ledger and decision log, and
[CHANGELOG.md](CHANGELOG.md) the versions. [changes/](changes) holds each change's record,
[solutions/](solutions/README.md) the decision records, and [desktop/](desktop/README.md) how the
Mac app was built.
