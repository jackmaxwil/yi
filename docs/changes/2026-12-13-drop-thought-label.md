---
version: 0.1473.0
issue: Refs #2959
shares: #2943 edits other parts of messages.rs; this touches only the thought label
shares: #2920 edits other parts of messages.rs; this touches only the thought label
shares: #2867 edits other parts of messages.rs; this touches only the thought label
shares: #2862 edits other parts of messages.rs; this touches only the thought label
---
Yi Desktop's chat, document and phone app drew a closed thought as `Thought · ` and its first line, and an open thought's header as `Thought`. The row already carries the ▸/▾ mark and the faint colour, so the word said nothing. A closed thought now shows only its first line and an open one's header only the mark; the screen-reader labels "Open the thought" and "Close the thought" stay. The terminal UI and console keep `∴ thought · 24s · 8.3k chars`, since that row has no thought text and the word is its subject.
