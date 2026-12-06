---
version: 0.1288.0
issue: Refs #2163
---
A search hit printed by a shell command, `path:line:text`, has its file and line coloured whether or not the matched line is indented. Before, a line that starts at the first column left its location plain: `grep -n` puts no space after the second colon, so `crates/acp/src/lib.rs:35:use` was one word, and the word did not read as a file. Three hits in a row came out coloured, plain, coloured. The location is now read off the head of such a word, with its column when there is one.
