---
name: tool-schemas
description: >
  Deferred tool schemas: read `yi://tools/<name>` for a tool's parameter prose,
  `yi://tools/<name>/schema` for its whole schema, and `yi://tools` for the index of
  which tools defer. Use when a call to advise, plan, wait, web_search, show, offer,
  annotate, ask_user, get_context, session_search or session_new is refused, when a parameter's
  meaning is not in the table, or when you need to know which tools carry their whole
  description. Do NOT use it to learn a core tool: read, edit, write, grep, bash and
  ipython keep their prose in the table.
match_phrases: |
  ask: tool schema | show tool schema | schema for tool | read tool schema
  ask: tool parameters | parameter meaning | what parameter does tool take
  ask: tool arguments refused | invalid tool arguments
  ask: tool call refused schema | deferred tools | which tools defer
  ask: yi tools index | tool description missing | unknown tool field
near_miss: |
  Design a database schema for invoices.
  List the tools you can call.
  Change the schema version in the session file.
  Call a bunch of tools and tell me how it went.
---

# tool-schemas

`yi://tools` → the index → `read("yi://tools/<name>")` for the prose → `yi://tools/<name>/schema` for the schema

## What the table shows

A tool whose parameter prose is deferred carries its **shape** in the tool table: every
type, enum, bound, default and required key, and none of the `description` strings below
the schema root. The tool's own one-line summary stays, and it names the address its prose
moved to. A call built from the shape alone validates and decodes exactly as before; only
the words that tell you what a parameter means are elsewhere.

The deferred tools are `advise`, `plan`, `get_context`, `wait`, `web_search`, `show`, `offer`,
`annotate`, `ask_user`, `session_search` and `session_new`. Every other tool in the table
is whole: its descriptions are already where you are reading.

## The three addresses

- **`yi://tools`** is the index: every tool a session can call, its first description
  line, and whether it is whole or shape-only. Open it when you want to see the tool
  surface rather than guess at it. It needs a session; a reader without one is told so.
- **`yi://tools/<name>`** is the guide: the tool's teaching prose, then its whole schema
  pretty-printed, every parameter documented. This is what the tool's own description
  points at.
- **`yi://tools/<name>/schema`** is the schema alone, with its descriptions. Reach for
  this one when you know which parameter you need and want only its meaning.

Read one address, not three. A guide already carries the schema.

## When a call is refused

A deferred tool whose `validate` refuses a call answers with the reason and then the
address:

```
missing required string argument: question
read("yi://tools/ask_user/schema")
```

Run that read before sending the call again; the parameter's meaning is in the answer.
A core tool's refusal names no address, because its description is already in the table.

## What this is not

There is no dispatcher tool and no provider-native deferral here: the table is
byte-constant for a session, and a guide read lands after the cached prefix, so the
prompt cache survives. Do not call a tool just to see its schema.
