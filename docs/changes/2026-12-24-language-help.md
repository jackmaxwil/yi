---
issue: Closes #3210
shares: #3284 its start pack adds a module line to the two lists and its own paragraph of the design
shares: #3292 a draft for another tool of the agent; both add their own line to the lists of tools, settings and modules
shares: #3141 its language engine is taken into this branch and changed here, so the two land as one
shares: #3303 it changes the design's section on subagents; this one its crate table and the row of the request
shares: #3305 the same section on subagents, on top of #3303
shares: #3304 each adds a function of its own to the file of keys, a hundred lines apart
growth: +6830 the engine's questions answered off the worker's loop, one server a language and folder with its trust, sandbox and idle stop, the typed answers beside the model's text, the one client the three apps share (`yi_types::lang::Help`) and the terminal's popups; weighed for deletion: the warm broker and the cancel that ended a server (both deleted), several servers for one language (kept, the model's tool asks them all), the Desktop's own language client and its fixtures (deleted), a list of completions kept by the host (refused, the app filters what it has as letters come), and hints in the terminal (not built, a terminal cell cannot hold a word between two others)
raise: crate ai +6
raise: crate acp +162
raise: crate lsp +246
raise: crate cli +18
raise: crate console +2207
raise: crate runtime +2268
raise: crate tools +33
raise: crate types +2007
raise: crate permission +15
raise: comments +457
raise: tests +6431
cut: none crates/console/src/app/chat.rs
cut: desktop/crates/sources/src/lsp/client/tests.rs | fn a_message_past_the_cap_ends_the_server_with_an_error() -> Result<(), Box<dyn Error>> { | the Desktop starts no language server of its own; the host's client keeps its limits, tested in `crates/lsp` and `crates/runtime/tests/lsp_life.rs`
cut: desktop/crates/panes/src/lsp/marks.rs | pub fn open(win: &mut Win, path: &str, rev: u64) { | the host is told of the text itself (`code_view/help.rs`), not of a file by its revision on disk
cut: desktop/crates/panes/src/lsp/marks/tests.rs | fn the_fix_button_applies_the_fix_row_it_is_for() -> Check { | a fix is made in the unsaved text; `code_view/help/tests.rs` has it there
cut: desktop/crates/panes/src/lsp/pane/tests.rs | fn restart_on_an_open_server_asks_the_source_for_that_server_alone() -> Check { | the host restarts it; the test is there under the host's verb
cut: desktop/crates/panes/src/code_view/refs.rs | fn servers(table: &Table) -> impl Iterator<Item = &str> { | the host answers for one server a language, so a list names none
cut: desktop/crates/panes/src/code_view/refs/tests.rs | fn the_panel_stops_waiting_when_the_source_says_there_is_no_answer() -> Check { | there is no source to say so; the answer itself ends the wait
cut: desktop/crates/panes/src/code_view/pane/tests.rs | fn a_file_changed_on_disk_shows_its_new_error_with_a_count_in_the_bar() -> Check { | the count comes with the host's answer; tested in `code_view/help/tests.rs`
cut: desktop/crates/ui/src/code/hover.rs | pub struct Asked(VecDeque<(String, u64)>); | a card is one question of the shared `Help`, which holds what it asked
cut: desktop/crates/ui/src/shown.rs | fn panes_in<'a>(hub: &'a Hub, thread: &'a Thread) -> &'a str { | its one caller pointed the Desktop's own servers at a folder
cut: desktop/crates/app/src/start.rs | fn a_changed_lsp_table_is_put_on_the_daemon_by_the_main_windows_poll() | the servers are the host's own, so the Desktop puts no list of them there
cut: desktop/crates/phone/src/root/tests/all.rs | fn the_phone_carries_every_language_command() -> Check { | the rows gate in `phone/src/root/tests/rows.rs` presses every command on a phone
cut: desktop/crates/phone/src/start/far/shared.rs | fn a_phone_shows_the_hosts_desktop_language_servers_and_their_cut() -> Check { | a phone asks the host for its servers as the Mac does
cut: none crates/lsp/src/edit.rs
cut: none crates/lsp/src/protocol.rs
cut: none crates/lsp/tests/fixtures/fake/server.py
cut: none crates/types/tests/acp_methods.rs
cut: none desktop/crates/app/src/shell/view/tests/beside.rs
cut: none desktop/crates/app/src/shell/view/tests/tools.rs
cut: none desktop/crates/app/src/windows/hub.rs
cut: none desktop/crates/core/src/feed.rs
cut: none desktop/crates/panes/src/lsp/marks/surface.rs
cut: desktop/crates/panes/src/lsp/pane/bars.rs | out.write_str("No problems") | a count of rows cannot say it; the list says what the file in front says of itself
cut: none desktop/crates/phone/src/start/far/page.rs
cut: none desktop/crates/phone/tests/journey.rs
cut: none desktop/docs/architecture.md
cut: none desktop/tests/journeys/all/run.py
cut: desktop/crates/core/src/wire/request.rs | pub fn feed_put(feed: FeedId, table: &impl Rows) -> Value { | the host has its own language servers, so the Desktop puts no list of them there
cut: desktop/crates/core/src/command/tools.rs | pub const OPEN: CommandId = CommandId("lsp.open"); | the host is told of a file's text with each question, so no command opens one
cut: desktop/crates/phone/src/start.rs | offered: Option<Receiver<PaneKind>>, | a phone asks the host itself for every panel, so none is offered later by a Mac app
cut: desktop/crates/ui/src/grid_view/aimed.rs | if wire.served.is_some() && FROM_THE_MAC.contains(&command) { | the host carries out every language command, so a phone hides none
cut: desktop/crates/ui/src/code/marks.rs | pub fn glyph(mut self, line: LineNo, glyph: Glyph) -> Marks { | a line's problem has a column of its own, and its fixes are offered with the problem's card
cut: desktop/crates/ui/src/code/view/tests.rs | .glyph(line(20), Glyph::Fix) | the bulb it drew is gone; the test now holds the problem mark to its own column
cut: none crates/console/src/menu.rs
cut: none desktop/crates/core/src/reduce/drafts/stand_in.rs
cut: none desktop/crates/ui/src/code/edit.rs
cut: none desktop/crates/ui/src/code/edit/tests.rs
cut: none desktop/crates/ui/src/menu/context.rs
cut: none crates/acp/src/daemon.rs
cut: none crates/console/src/search_view.rs
cut: none crates/runtime/src/draft/edits.rs
cut: none crates/types/src/search.rs
cut: none desktop/crates/panes/src/search/pane/rows.rs
cut: none crates/acp/src/search.rs
cut: none crates/console/src/app/draft.rs
cut: none crates/console/src/draft.rs
cut: none crates/runtime/src/timeline/events.rs
cut: none scripts/guardrails/baselines/schemas.lock
cut: desktop/crates/phone/src/start/far.rs | pub use yd_core::feed::SHARED; | a phone asks the host for its language servers itself, so nothing of the Mac app's is shared with it any more
cut: desktop/crates/panes/src/code_view/bars.rs | fn standing(now: Millis, draft: &Draft, up: bool) -> Option<String> { | on a phone it no longer says how long ago the words were kept, only that they are: there is no room beside the rest
cut: desktop/crates/panes/src/code_view/edit.rs | let found = crate::lsp::marks::waves(pane.model(), path, disk); | a problem comes from the host already placed in the unsaved text, so the app no longer moves the saved file's problems into it
cut: desktop/crates/panes/src/code_view/pane.rs | fn told(key: &str, path: &str, rev: u64) -> El { | the host is told of the text itself (`code_view/help.rs`), not of a file by its revision on disk
cut: desktop/crates/ui/src/code/view.rs | Some(Glyph::Fix) => line.child( | a server is asked for fixes only when a person asks at the caret, so no line is known to have one before; its problem has the mark
cut: none crates/acp/src/lib.rs
cut: none crates/acp/src/settle.rs
cut: none crates/console/src/editor_view.rs
cut: none crates/types/src/draft.rs
cut: none desktop/crates/panes/src/code_view/edit/tests.rs
cut: none desktop/crates/sources/src/lsp/fake/server.py
decision: language help belongs to the host and is the same in every app: one server for each language and folder answers the terminal, the Mac, the phone and the model's tool, reads a person's unsaved text at the revision the app names, and runs restricted (Yi's sandbox, no network, writes to its own cache alone, a project's build scripts and plugins off) until a person answers once for that folder; the apps' switch `lsp.apps` is on and the model's `lsp.enabled` stays off, so nobody pays for a tool they did not ask for | the owner's rule "yi tui desktop and ios mobile must have parity", and the review of #3141, which found that a question held up the worker, that a cancel threw the loaded project away and that restricted was a list of polite options; a client in each app would have been a third and a fourth copy of the Desktop's | delete `_yi/lsp`'s typed items, `yi_types::lang` and the apps' help, and give the Desktop its own client back from this change's parent
ledger+: language intelligence | every app asks through `_yi/lsp`: completions with their documents, a call's parameters, hover, definition, references, rename, quick fix, format, outline and symbols by name, about unsaved words where there are some; a rename or fix that reaches other files is shown line by line, made whole or not at all, and can be put back; a folder's own code runs only after one answer kept for every app, and a language with no server says which command installs it (`lsp_wire::two_apps_ask_about_one_draft_and_a_cancel_overtakes_its_question`, `lsp_wire::one_app_answers_for_a_folder_and_every_app_on_it_has_the_answer`, T2)
ledger+: console editor and viewers | completions open under the line as it is typed and take Enter or Tab only once one is chosen, with a card for a name, a call's parameters, problems, rename, quick fix, outline and symbols on ⌥ keys or the ⌥c menu (`console_code::enter_is_the_texts_until_a_completion_is_chosen`, `console_code::a_name_is_followed_to_its_places`, T2)
ledger+: desktop app | language help comes from the host, over the file as it is typed into: a list under the line on the Mac, words over the keyboard on the phone, a card at rest or from the menu of a long press, and rename, quick fix, format, outline and symbols (`code_view::help::tests::typing::enter_is_a_new_line_until_a_completion_is_chosen`, `code_view::help::tests::typing::a_phone_offers_the_words_over_its_keyboard`, T0)
---
A file that is typed into now has language help in all three apps, from one place. The host starts
the language server a file needs, once for the folder, and answers the terminal, the Mac and the
phone alike; the Mac app no longer starts servers of its own. Words that are typed and not saved
are what the answers are about, so a completion or a problem is never put in the wrong place: an
answer about older words is moved with them or dropped. That holds for every file with unsaved
words, not only the one asked about: an answer that points into words the server did not read is
refused. A file is said to have no problems only once its server has read that very text. Completions open as letters come. Enter and
Tab stay the text's own until one is chosen, the line being typed is never covered, and Esc closes
the list and nothing else. A completion replaces the word it was asked for, wherever that word is
by then, and with two carets none is offered. A key pressed right after a completion is taken
lands after it. A slow server holds up nothing, and leaving a word cancels its question without
ending the server. One that is still starting after half a minute says so, with how to restart it.

Every app has the same commands: completions by hand, what a name is, definition, references,
rename, quick fix, format, outline, symbols by name, the problems of the file as a list, and
restarting the servers. The phone has them in the row over its keyboard and in the menu of a long
press. Its marks for problems, breakpoints and tests share one column beside the line numbers, which
is there only in a file that has a breakpoint or a test. ⌘-click in the Mac's editor now follows a name, so a second caret is added with ⌥-click,
which the Edit menu says beside its own command for it. A rename stays with its word while another
app types, and the host refuses it if another word is at that place by then, however slow the link.
What was refused stays in sight until the person does the next thing. What is asked for without a
connection is refused in words and never sent later. An answer for a file whose
pane was left goes into the words the file has now. Saving a file tells its server, so what a server
checks on a save runs. A host too old for language help says so and what to do.

A rename, a quick fix or a format of one file changes its unsaved text, and one undo takes it back.
One that reaches other files is shown first, every line with a tick, and is made through the edit
set of the search and replace change: every file, or none if one of them changed meanwhile or has a
clash still to settle. If a write itself fails, on a full disk say, the files before it stay changed:
the answer says so, and Undo puts them back. In the terminal `y` makes it, only while
its list is on screen, and a pane too short for the list says so; a held Enter makes it in no app. A rename begins on a name and nowhere else. The timeline of each file says what it was, "Renamed in an editor" and not
"Saved". While a file's clashes or its timeline stand where its text was, these commands say so
instead of changing words nobody sees. A server hears of every file Yi writes itself: a replace and
its undo, main brought into a chat's copy, that copy merged into the project, a piece put back, and
what the hooks of a commit wrote. It hears within about a second of what the agent's tools and shell
commands wrote, and the marks in every app follow. That holds for up to 20,000 files that the server
reads among the first 200,000 entries of the folder, and for every file that an edit or a write
names; past that the file's note, the list of servers and the model's answer say that only a part is
watched. In a home folder nothing is, and they say that too. "No problems" is said only of the very
text a server read, in a project that it hears every change of. The list of problems on the Mac
and the phone says of the file in front what the file itself says, and with no file in front "No
problems reported", which claims nothing. Beside several files it says that only where none of them
says more, and otherwise which file it speaks of. A server's late word is told by the text it is about,
of the last 64 the host gave it, so a letter typed, erased and typed again does not leave a file
unchecked. A C or C++ file is checked again
after every write, so an include with any ending or in a folder that git ignores counts too. No server is given the words of a key store or of a place a session
may not read, wherever either is linked to, and no list shows a line of one; a fix never reaches git's
own files, by whichever name.

In the terminal and on the Mac a line with a problem has a mark in the margin, in a place of its own
beside the breakpoint's and the test's, so none covers the number.

A chat whose files a person works in counts as used, not only one with a turn: opening a file it did
not have open yet, typing, saving and undoing, search and replace, the timeline, answering a clash,
tests, the debugger, a commit and questions about the language. What an app asks by itself does not
count, nor what an app asks in the same words by itself (a file open already, a look at a clash or at
what is on disk now), nor an edit that is refused, so a chat that is only shown may still leave
memory after ten minutes. It then comes back to the same copy of the project, unless another chat
took that copy meanwhile, and the next press and what is typed after it reach the file.

No code of a folder runs because a file was opened. The server runs in Yi's sandbox with no network
and may write only its own cache, and the settings that run build scripts, plugins or a project's
own compiler are off. A program from the project's own folders, from the repository around them or
from the one a chat's copy was cut from is not run either, nor one that a chain of links leads to
through them. That is the rule for every program Yi starts by its name, so it holds as well for the
project Yi was started in and for the copies Yi makes for chats, whose programs are run for no other
folder, a trusted one included. Where a home is itself kept in git, what stands in it counts as a
project's to a folder of that repository, and a link there is still the person's own. The servers Yi
installed (`~/.yi/lsp`) and the folders a person trusted (`~/.yi/trust.json`) can be read by an agent
and not written, also in a chat on the home folder. One that a setting names by its whole path is judged by what it leads to. A place that may not be read stays closed to the server where it is a link into the
project, and one linked there later ends the server that could read it. No rename or fix is written
into git's own files. Some help needs that code: the file then
shows one short question, the same in every app, answered once in any of them and remembered by the
host. A server of a trusted folder runs that code without
Yi's own provider keys or those the person's providers name, and what a server started in the background ends with it. Where a machine has no sandbox the settings alone hold, and the question and the list of
servers say so. A server that reports its progress may take five minutes to start; a silent one is
given up after thirty seconds. A project with no commit says that it needs a first one before its
chats get their own copy. A language with no server on the
machine names the command that installs it; nothing installs itself. A command that can ask nothing
now is dim and says why, on the Mac and the phone. A server nobody asked anything
for ten minutes is stopped, and eight run at once at most.

The model's `lsp` tool is a separate switch and stays off, and while it is off its text is in no
prompt. `yi lsp` and the tool answer as they did.

Two limits. A server that a person set up under a name of its own, such as `clangd-18`, is not told
of saves as `clangd` is, so after a build its files may be checked late. With a chat in the home
folder itself rust-analyzer and gopls are not found where rustup and Go put them, for they lie in
that chat's own folder; a chat in a project finds them.
