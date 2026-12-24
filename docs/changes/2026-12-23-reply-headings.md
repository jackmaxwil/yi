---
version: 0.1593.0
decisions: D929
issue: Closes #3195
decision: a reply's Markdown is set by one style in the chat, the full-screen chat and the notebook: headings step down 19, 15.5, 13 and 11.5 points on an 11.5-point body in white, the first with a line under it, lists start 15 points in, and a line that is only bold is the smallest heading; colour stays for links | the owner, 2026-12-23: "Can we work on improving markdown: better differentiating Markdown headings h1, h2, h3, h4", then "Build B" to three looks drawn on one page; the third put blue on headings and inline code, which half of 956 recent replies use, so a link no longer stood out | give `theme/prose.rs` another set of sizes; every view follows it
shares: #3141 its draft of 2026-12-21 also edits the chat's message and view files; each change here is a few lines in them
shares: #3193 this branch is stacked on it
ledger~: desktop app | a reply's words are paced as the terminal paces them (`a_burst | a reply's four heading levels step down in size, an only-bold line is the smallest, and its lists start near the edge, in one style for the chat, the full-screen chat and the notebook (`chat::pane::tests::page::a_replys_headings_step_down_and_its_lists_stay_near_the_edge`, T0); a reply's words are paced as the terminal paces them (`a_burst
cut: none desktop/crates/ui/src/theme/scale.rs
cut: none desktop/crates/panes/src/chat/messages.rs
cut: none desktop/crates/panes/src/chat_doc/view.rs
---
Replies in the desktop and phone apps are set like a document. The four heading levels step down in size, the first has a line under it, and each sits close to the text it heads. Headings and bold are white over slightly softer text.

Lists start near the edge: about 18 points of a phone's glass where they started 39 in, and 37 for a nested one where it was 78. Bullets and numbers are larger. Quotes have a blue bar, and tables and code have clearer edges.

A line that is only bold, which Yi writes over a short section, is drawn as the smallest heading. The full-screen chat and a notebook's Markdown now look the same as the chat, at their own text size. A number alone on a line inside a code block no longer gains a backslash.
