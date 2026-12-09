---
issue: Closes #2838
cut: none crates/runtime/src/fetch/read.rs
cut: none crates/types/tests/acp_methods.rs
shares: #2824 both edit skills/yi/remote/SKILL.md; this branch appends one bullet on `_yi/read` at the end of the list
shares: #2823 both edit crates/acp/src/lib.rs, docs/YI_DESIGN.md; this branch adds a `mod read;` line, one route arm beside `_yi/suggest`, one method-table row and one clause of §10's `local` row
shares: #2822 both edit crates/acp/src/lib.rs, docs/YI_DESIGN.md; this branch adds a `mod read;` line, one route arm beside `_yi/suggest`, one method-table row and one clause of §10's `local` row
shares: #2818 both edit docs/YI_DESIGN.md, skills/yi/remote/SKILL.md; this branch adds one method-table row, one clause of §10's `local` row and one closing skill bullet
shares: #2817 both edit crates/acp/src/lib.rs, docs/YI_DESIGN.md; this branch adds a `mod read;` line, one route arm beside `_yi/suggest`, one method-table row and one clause of §10's `local` row
shares: #2810 both edit crates/runtime/src/subagent.rs; this branch adds a three-line `resolver()` getter beside `set_resolver`
shares: #2730 both edit crates/runtime/src/fetch/mod.rs; this branch changes one `pub use read::…` line
shares: #2728 both edit crates/runtime/tests/integration.rs; this branch adds one `mod client_read;` line
raise: crate acp +40, crate runtime +70, crate types +31, tests +262, comments +6
decision: a client that shares no disk with the host reads a file or lists a folder through the session's worker with one `_yi/read {sessionId, address, offset?, limit?}`, served by the resolver the model's own `read` uses, under that session's wall, with the model's cut row; a `local://` folder answers its names | the owner, 2026-12-07, on how a far client should get files: "One 'read this address' request"; this takes for far clients the worker fetch that #2801's change file rejected for the console, since a phone has no disk of the host's to fall back on | drop the method and the folder branch of `local://`; Desktop keeps reading its own disk
ledger+: ACP v2 server | a far client reads through the worker: `_yi/read` answers any resolver address as the model's `read` sees it, refused by the session's wall by name, a `local://` folder as its names (`acp_protocol::a_far_client_reads_a_file_and_a_folder_through_the_worker`)
---
A client on another machine can now open a file or list a folder of the host's checkout: `_yi/read` takes an address (`local://src/lib.rs`, `local://.`) and answers the text the model would read, under the session's own wall, with the same cut row past 51,200 bytes and the offset that reads on. The model's `read` of a `local://` folder now lists its names instead of failing.
