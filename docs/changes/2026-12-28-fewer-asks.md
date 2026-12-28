---
issue: Closes #3306
decision: a push goes on the press, to the main branch as to any other, and is still never forced; the rest of D962 stands | the owner, 2026-12-28, of the five guardrails listed to him: "Remove those five" | put the question back in `runtime/src/commit/push.rs`, the console's `commit.rs` and `desktop/crates/core/src/reduce/commits.rs` from this change's parent
decision: a key answers the approval or question that stands there, long or short, scrolled or not; one not drawn yet is shown first, and a key's own repeat answers nothing; it replaces D958 | the owner, 2026-12-28: "Remove those five"; an ask longer than its card could not be answered from the keyboard at all | put `Read` and the reading guard back in `desktop/crates/panes/src/chat/read.rs` from this change's parent
decision: a program the host starts is the first of its name on PATH, as a shell in that folder finds it, also where it stands in the project; git keeps its one door with hooks, fsmonitor and signing off, and this amends D527 | the owner, 2026-12-28: "Remove those five"; a project that puts its own tools on PATH had them passed over or refused | put the whole-tree refusal back in `host_path` in `crates/tools/src/process.rs` from this change's parent
decision: `debug://` shows the agent what a person's debugger fetched as it is, whatever a value is named | the owner, 2026-12-28: "Remove those five"; a name says little of a value, and hiding it kept the agent from the bug it was asked about | put the redaction back in `page` in `crates/runtime/src/debug/page.rs` from this change's parent
decision: an old version at `checkpoint://` is judged by the path in its address, from the reader's folder, as before the file timeline | the owner, 2026-12-28, of the refusal of every snapshot to an agent kept out of a folder: "Remove it too" | put `check_url_beside` back in `crates/runtime/src/wall.rs` from this change's parent
ledger~: console editor and viewers | `0`, `u` and a `p` to the main branch ask on screen | `0` and `u` ask on screen
ledger~: debugger | what a person's app has fetched, secrets hidden, and cannot | what a person's app has fetched, as it is, and cannot
---
**Six questions, blocks and hidden values are gone.** A pressed button now does its thing.

**Push.** Pushing to the main branch goes at the first press, in the terminal and on the Mac and the
phone. It used to ask "Push to origin/main? The project's work lands there." The app sends an older
host the yes that host still asks for. Putting work back, starting over, landing and stopping
bringing main in ask as before.

**Stop on an agent** stops it at once: in its menu, its row in the chat, the head of its chat and
the Agents panel, and with `x` in the terminal. It used to want a second press.

**Keys on an approval or a question.** Return, ⌘Return, Esc, a digit or typed words answer the one
that stands there, however long it is and wherever you scrolled. Before, a key only moved the text
on until all of it had been on screen, and never answered a command over 2,000 characters. A held
key still answers one and no more, and a key pressed before the card is drawn still answers nothing.
A card shows the first 2,000 characters and says so; the command's row in the chat shows more.

**Programs in your project.** Yi starts the first cargo, go, pytest, git or other program on your
PATH, as your shell does. It used to pass over, or refuse, one that stands inside the project. A
program the agent wrote into a project folder that is on your PATH can therefore be started by Yi
itself, outside the sandbox.

**Debugger values.** The agent reads variables and output at `debug://` as they are. A value whose
name looked like a password or a key used to be hidden from it. Secrets you gave Yi to keep are
still taken out of everything the agent reads.

**Old versions of files.** An agent that is kept out of a folder can read old versions of the other
files again. It used to be refused all of them. An old version of a file under the closed folder
stays closed at the address that names that folder; a snapshot taken by a chat that worked inside
the closed folder names its files without it, and is open.
