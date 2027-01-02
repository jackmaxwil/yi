# A skill for every tool

The owner, 2026-10-30: "every new feature, tool, pattern, etc available to Yi, MUST BE TAUGHT TO YI
with a visible schema and skill. Skills are lazy loaded with a pointer but always a representative
description and compact info."

A tool, plugin, `yi` subcommand or flag, config key, marker or file format lands with the shipped
skill that teaches it, and leaves with it. The skill says when to reach for the feature, how its
calls combine and how to recover, never the schema again. Its frontmatter says `covers: tool:<name>`
or `covers: plugin:<name>`, and the first 60 characters of its description carry it. The pull
request body names the skill and its catalog line. A gate holds tools and plugins; the reviewer
holds the rest. Before adding or changing one, read `.ruler/skills/yi-dogfood/SKILL.md`.
