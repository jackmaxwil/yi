---
version: 0.1645.0
decisions: D966, D967, D968, D969, D970
issue: Closes #3306
decision: a push goes on the press, to the main branch as to any other, and is still never forced; the rest of D962 stands | the owner, 2026-12-28, of the five guardrails listed to him: "Remove those five" | put the question back in `runtime/src/commit/push.rs`, the console's `commit.rs` and `desktop/crates/core/src/reduce/commits.rs` from this change's parent
decision: a key answers the approval or question that stands there, long or short, scrolled or not; one not drawn yet is shown first, and a key's own repeat answers nothing; it replaces D958 | the owner, 2026-12-28: "Remove those five"; an ask longer than its card could not be answered from the keyboard at all | put `Read` and the reading guard back in `desktop/crates/panes/src/chat/read.rs` from this change's parent
decision: a program the host starts is the first of its name on PATH, as a shell in that folder finds it, also where it stands in the project; git keeps its one door with hooks, fsmonitor and signing off, and this amends D527 | the owner, 2026-12-28: "Remove those five"; a project that puts its own tools on PATH had them passed over or refused | put the whole-tree refusal back in `host_path` in `crates/tools/src/process.rs` from this change's parent
decision: `debug://` shows the agent what a person's debugger fetched as it is, whatever a value is named | the owner, 2026-12-28: "Remove those five"; a name says little of a value, and hiding it kept the agent from the bug it was asked about | put the redaction back in `page` in `crates/runtime/src/debug/page.rs` from this change's parent
decision: an old version at `checkpoint://` is judged by the path in its address, from the reader's folder, as before the file timeline | the owner, 2026-12-28, of the refusal of every snapshot to an agent kept out of a folder: "Remove it too" | put `check_url_beside` back in `crates/runtime/src/wall.rs` from this change's parent
shares: #3298 it adds languages beside these places; one small clash in the Stop row of the agent's menu, settled in whichever lands second
shares: #3305 it changes other rows of the design; the two merge clean
shares: #3307 it changes other rows of the design; the two merge clean
shares: #3303 it changes other rows of the design; the two merge clean
shares: #3292 it adds advice elsewhere in the files; the two merge clean
shares: #3284 it changes other rows of the design; the two merge clean
shares: #3141 its conflicts are with main already; this takes lines out elsewhere in the files
ledger~: console editor and viewers | `0`, `u` and a `p` to the main branch ask on screen | `0` and `u` ask on screen
ledger~: debugger | what a person's app has fetched, secrets hidden, and cannot | what a person's app has fetched, as it is, and cannot
cut: crates/types/src/commit.rs | pub fn question(&self) -> String { | a push to the main branch is not asked about
cut: crates/runtime/src/commit/push.rs | let head = format!("refs/remotes/{name}/HEAD"); | which branch the project lands on was looked up only for that question
cut: desktop/crates/core/src/reduce/commits.rs | let sure = confirmed.as_ref() == Some(&to.branch); | a push goes on its first press
cut: desktop/crates/ui/src/menu/context.rs | pub const LOST: &str = "What it has not finished is lost. Press again to stop it."; | one press stops an agent
cut: desktop/crates/panes/src/chat/pane/child.rs | pub(crate) fn ending(hub: &Hub) -> Option<&Child> { | one press stops an agent
cut: crates/tui/src/agents.rs | fn armed_row(&self) -> Option<usize> { | one press of x stops an agent
cut: desktop/crates/panes/src/chat/read.rs | fn watched(part: El, pane: PaneId, id: &str, mark: impl Fn(&mut Seen, bool) + 'static) -> El { | a key answers an ask that was not read to its end
cut: desktop/crates/panes/src/chat/approval.rs | let parts: Vec<String> = ask.offers().map(|offer| drawn(&offer).3).collect(); | a key needs no button of the card on screen
cut: desktop/crates/panes/src/chat/question.rs | pub(super) fn unread(win: &mut Win, tx: &mut Tx, pane: PaneId) -> bool { | a key answers a question that was not read to its end
cut: crates/tools/src/process.rs | fn made_from(repo: &Path) -> Option<PathBuf> { | a program is the first on PATH, whichever folder it stands in
cut: crates/runtime/src/testing/runners.rs | fn found(&self, program: &str, alone: bool) -> Option<String> { | a program is the first on PATH, whichever folder it stands in
cut: crates/runtime/src/debug/page.rs | const HIDDEN: &str = "[redacted]"; | the agent reads what the debugger shows as it is
cut: crates/tools/src/redact.rs | pub fn quoted_secrets(text: &str) -> Vec<std::ops::Range<usize>> { | only the debugger's page asked for it
cut: crates/runtime/src/wall.rs | fn slashed(entry: &Path) -> bool { | an old version is judged by the path in its address alone
cut: none crates/cli/tests/commit_wire.rs
cut: none crates/cli/tests/tests_wire.rs
cut: none crates/console/src/app/commit.rs
cut: none crates/console/src/app/commit/tests.rs
cut: none crates/console/src/app/commit/tests/press.rs
cut: none crates/console/src/app/show.rs
cut: none crates/console/src/commit.rs
cut: none crates/runtime/src/debug/launch.rs
cut: none crates/runtime/tests/commit.rs
cut: none crates/runtime/tests/debug.rs
cut: none crates/runtime/tests/environment.rs
cut: none crates/runtime/tests/timeline.rs
cut: none crates/tui/src/pick.rs
cut: none crates/tui/tests/agents.rs
cut: none crates/tui/tests/pick.rs
cut: none crates/types/tests/commit_picks.rs
cut: none desktop/crates/app/src/shell/view/tests/children.rs
cut: none desktop/crates/app/src/shell/view/tests/rows.rs
cut: none desktop/crates/core/src/reduce/commits/tests.rs
cut: none desktop/crates/panes/src/agents/pane.rs
cut: none desktop/crates/panes/src/changes/pane/foot.rs
cut: none desktop/crates/panes/src/changes/pane/foot/tests.rs
cut: none desktop/crates/panes/src/chat/pane/agents.rs
cut: none desktop/crates/panes/tests/support/arrive.rs
cut: none desktop/crates/panes/tests/support/does.rs
cut: none desktop/crates/phone/src/root/tests/rows.rs
cut: none docs/YI_DESIGN.md
---
**Six questions, blocks and hidden values are gone.** A pressed button now does its thing.

**Push.** Pushing to the main branch goes at the first press, in the terminal and on the Mac and the
phone. It used to ask "Push to origin/main? The project's work lands there." The app sends an older
host the yes that host still asks for. Putting work back, starting over, landing and stopping
bringing main in ask as before.

**Stop on an agent** stops it at once: in its menu, its row in the chat, the head of its chat and
the Agents panel, and with `x` on either of the terminal's lists. It used to want a second press.

**Keys on an approval or a question.** Return, ⌘Return, Esc, a digit or typed words answer the one
that stands there, however long it is and wherever you scrolled. Before, a key only moved the text
on until all of it had been on screen, and never answered a command over 2,000 characters. A held
key still answers one and no more, and a key pressed before the card is drawn still answers nothing.
A card shows the first 2,000 characters and says so; the command's row in the chat shows more.

**Programs in your project.** Yi starts the first cargo, go, pytest, git or other program on your
PATH, as your shell does. It used to pass over, or refuse, one that stands inside the project. A
program the agent wrote into a project folder that is on your PATH can therefore be started by Yi
itself, outside the sandbox. An entry that is relative or empty counts too, such as `.`,
`node_modules/.bin` or a colon at the end: with one of them any project folder is on your PATH.

**Debugger values.** The agent reads variables and output at `debug://` as they are. A value whose
name looked like a password or a key used to be hidden from it. Secrets you gave Yi to keep are
still taken out of everything the agent reads.

**Old versions of files.** An agent that is kept out of a folder can read old versions of the other
files again. It used to be refused all of them. An old version of a file under the closed folder
stays closed to an agent at the project's top at the address that names that folder. An agent that
works in a subfolder can read it there, and any agent can read it at the closed folder's own id,
which git shows for each commit, in any snapshot.
