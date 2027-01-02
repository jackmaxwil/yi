---
version: 0.1668.0
issue: Closes #3336
cut: desktop/crates/core/src/reduce/commits.rs |             self.fail("The commit needs a message. Write one, or have Yi draft it."); | a refusal is two words, where the press was
cut: desktop/crates/core/src/reduce/drafts.rs |                 "Yi on {host} is older than this app: update it there to edit files" | an old Yi is told in one sentence everywhere: Update Yi on it
cut: desktop/crates/core/src/reduce/drafts/settle.rs |                     "Yi on {host} is older than this app and cannot stop a merge. Still merging…" | an old Yi is told in one sentence everywhere: Update Yi on it
cut: desktop/crates/core/src/reduce/past.rs |             None => Some("Yours, not saved yet"), | one word: Unsaved
cut: desktop/crates/core/src/settings/store/text.rs |         _ => format!("# {count} settings differ from the defaults\n"), | the settings as text went with the pane that drew them; the file itself is the text
cut: desktop/crates/panes/src/changes/pane.rs |         None => "Uncommitted in the working folder".to_owned(), | the picked scope in the bar says it
cut: desktop/crates/panes/src/changes/pane.rs |         let words = "This computer's Yi is older: update it to pick and commit changes from here."; | an old Yi is told in one sentence everywhere: Update Yi on it
cut: desktop/crates/panes/src/changes/pane/back.rs |             None => "Put these lines back as they were?", | the question is one word, and is asked only where nothing keeps the lines
cut: desktop/crates/panes/src/changes/pane/bring.rs |                 "{from} has moved on. It goes into {}, in the project folder.", | the line beside the button names the branch, and the press is the yes
cut: desktop/crates/panes/src/changes/pane/foot.rs |             _ => ("Draft again", CommitAct::Draft), | one word: Draft
cut: desktop/crates/panes/src/changes/pane/foot.rs |                     .key(format!("{}.takes.{}", self.key, file.path)) | the sheet over a phone's list named again the files ticked in the list
cut: desktop/crates/panes/src/changes/pane/lines.rs |             faint(tokens, "Comment on this line; ↵ adds it to the next prompt") | the field stands under its line
cut: desktop/crates/panes/src/changes/pane/merge.rs |             "Merge {} into {} in {}? {}, {}. A local merge: nothing is pushed.", | a merge is made by its press
cut: desktop/crates/panes/src/changes/pane/pieces.rs |         let unsaved = "Has unsaved words. A commit takes the file as it was last saved."; | one word: unsaved
cut: desktop/crates/panes/src/code_view/bars.rs |         None => "Your text is safe and nothing was overwritten.", | the two answers stand beside the line
cut: desktop/crates/panes/src/code_view/edit.rs |     "Add a Caret Below, or ⌥-Click", | a menu row says what it does in two words
cut: desktop/crates/panes/src/code_view/help/change.rs |         .then(\|\| does("make", Button::Primary, "Change them", Some("↵"), make)); | one word: Change
cut: desktop/crates/panes/src/code_view/help/view.rs |         None => "↓ chooses, then Return", | a list is chosen from with the arrows and Return everywhere
cut: desktop/crates/panes/src/code_view/past.rs | const SIDES: [&str; 2] = ["What it changed", "Against the file now"]; | one line for who wrote it, and the two sides in a word each
cut: desktop/crates/panes/src/code_view/refs.rs |         .child(text("Find references").font(BOLD).color(colour(tokens.fg))); | the tab has the name, and the count is in the list's first line
cut: desktop/crates/panes/src/code_view/settle.rs |     let said = text("This is the result. What you type here is what gets saved."); | the result is the text in the middle, which is typed in
cut: desktop/crates/panes/src/code_view/settle/draw.rs |                 self.does("own", "Write my own", Some("E"), \|win, pane, tx\| { | one word an answer
cut: desktop/crates/panes/src/debugger/desc.rs |         fact(row, "Type", "type"), | the row has them; a value the row cuts is whole when it is opened
cut: desktop/crates/panes/src/debugger/pane/header.rs |             .child(said(format!("pid {pid}"), tokens.dim)) | the number is in the tab's facts
cut: desktop/crates/panes/src/debugger/pane/session.rs |         (DebugStatus::Paused, "step") => "paused after a step".to_owned(), | the lit line shows why it stands
cut: desktop/crates/panes/src/debugger/pane/side.rs | pub const RULE: &str = "The agent can read this state. It cannot step."; | no person has to act on it
cut: desktop/crates/panes/src/debugger/source/plain.rs |             "Name a program or a source file, and what it takes.".to_owned(), | the field names itself, and a pointer on it tells the form
cut: desktop/crates/panes/src/design/pane.rs |     let who = text("The agent writes them into the code.") | the press that sends them says so
cut: desktop/crates/panes/src/files/pane.rs |         .child(hint("esc back to the tree")) | keys are on the keys' own page
cut: desktop/crates/panes/src/files/pane/body.rs |         format!("Changed in this thread · {}", data.changes.len()), | the same files were drawn twice: the tree marks them, and Changes lists them
cut: desktop/crates/panes/src/files/pane/marks.rs |             (_, 2) => Some("read twice".to_owned()), | how often a file was read changes nothing for a person
cut: desktop/crates/panes/src/ipython/pane.rs |     let title = thread.title.as_deref().unwrap_or("Untitled"); | the tab and the window have the chat's name
cut: desktop/crates/panes/src/search/pane.rs |     let chat = button(tokens, Button::Plain, "Add to chat", None) | one bar for what is chosen, and one word: Attach
cut: desktop/crates/panes/src/search/pane/rows.rs |         (true, ..) => Some("changed · tick again"), | the empty tick asks for it
cut: desktop/crates/panes/src/settings/pane.rs |                             .key(format!("{key}.title")) | one list at the left is the only way to a page; the tabs over it said the same
cut: desktop/crates/panes/src/settings/pane/act.rs |             let why = "This was changed elsewhere since you opened it. Press Save again to put yours in its place."; | four words, and the same second press
cut: desktop/crates/panes/src/settings/pane/groups.rs |     let only = text("Show only changed") | the list has the row Changed
cut: desktop/crates/panes/src/settings/pane/list.rs |         "permissions.allow" => "Add a call, such as bash cargo test*", | the field says Add; the form stays as its placeholder
cut: desktop/crates/panes/src/settings/pane/manage.rs |             format!("Adding {name} starts `{target}` on {place}. Press Add again to confirm.") | the press is the yes
cut: desktop/crates/panes/src/settings/pane/rows.rs |         (Some(_), true) => "you · changed", | a changed row has Reset, which says it
cut: desktop/crates/panes/src/settings/pane/scenes.rs |     scene("settings/bad-line", bad_line), | the settings as text are gone, and so are their scenes
cut: desktop/crates/panes/src/settings/pane/state.rs |             Tab::Group \| Tab::All \| Tab::Changed => "", | the pages are a list, not tabs
cut: desktop/crates/panes/src/settings/pane/update.rs |             "This gets the newest release, checks it, and puts it in place of Yi on {machine}, with Yi Desktop if it is there. Yi moves onto it once no turn is in the way, and this app joins it again. Press Confirm to start." | the press is the yes
cut: desktop/crates/panes/src/settings/text.rs |         .label("Settings as text") | the file is the text, and the form is beside it no more
cut: desktop/crates/panes/src/terminal/pane.rs |         let title = said.map(\|call\| format!("agent: {} · {}", first_line(call), state(call))); | the command is the name; only a failure is told
cut: desktop/crates/panes/src/testing/pane.rs |         let words = if on { "Show all" } else { "Only failed" }; | the line that counts the failures filters by a press
cut: desktop/crates/panes/src/testing/pane/rows.rs |         let words = "Tests in Rust, Python, JavaScript, TypeScript and Go files show here."; | an empty list needs no list of languages
cut: desktop/crates/panes/src/code_view/edit/steps.rs |     let had = count(edit); | the count of steps that no longer take back was for a line over the file, which is gone
cut: desktop/crates/sources/src/git/commits.rs |         &["log", "--no-color", format, "--name-only", &count], | a commit in the list is its words and its age; the number of its files is asked of git no more
cut: desktop/crates/panes/src/web/bar.rs |         chip(tokens, Chip::Plain, &format!("{w} wide"), None, false).key(format!("{key}.width")) | the page is what it is wide
cut: none desktop/crates/app/src/shell/view/tests/ipython.rs
cut: none desktop/crates/app/src/shell/view/tests/joined.rs
cut: none desktop/crates/app/src/shell/view/tests/phone.rs
cut: none desktop/crates/app/src/shell/view/tests/rows.rs
cut: none desktop/crates/core/src/reduce/drafts/tests.rs
cut: none desktop/crates/core/src/reduce/past/tests.rs
cut: none desktop/crates/panes/src/changes/pane/foot/tests.rs
cut: none desktop/crates/panes/src/changes/pane/tests.rs
cut: none desktop/crates/panes/src/changes/pane/tests/bring.rs
cut: none desktop/crates/panes/src/code_view/edit/tests.rs
cut: none desktop/crates/panes/src/code_view/edit/tests/past.rs
cut: none desktop/crates/panes/src/code_view/edit/tests/settle.rs
cut: none desktop/crates/panes/src/code_view/help/tests/typing.rs
cut: none desktop/crates/panes/src/debugger/pane/tests.rs
cut: none desktop/crates/panes/src/design/pane/tests.rs
cut: none desktop/crates/panes/src/files/pane/tests.rs
cut: none desktop/crates/panes/src/search/pane/tests.rs
cut: none desktop/crates/panes/src/settings/pane/tests.rs
cut: none desktop/crates/panes/src/terminal/pane/tests.rs
cut: none desktop/crates/panes/src/testing/pane/tests.rs
cut: none desktop/crates/panes/tests/support/does.rs
cut: none desktop/crates/panes/tests/support/gaps.rs
cut: none desktop/crates/panes/tests/support/kept.rs
cut: none desktop/crates/phone/src/root/tests/rows.rs
cut: none desktop/docs/architecture.md
cut: none desktop/docs/parity.md
cut: none desktop/tools/parity/seen.json
---
The panes of a checkout say less: Changes, Code, Files, Search, Settings, Tests, Debugger, Browser, Design, Terminal and IPython, on the Mac and on the phone. A sentence that explained what stood beside it is gone, a button is one word, and the same act has the same word in every pane: Revert, Attach, Run.

A press does its thing. Lines and pieces are reverted, a merge is made, Yi is updated, an extension is installed or removed, and a server is logged in to or added on one press. What is lost for good still asks first, in one word: on the Mac that is also the Revert of lines in the Branch view, which git undoes in the folder and nothing keeps.

Settings is one list. Its groups, Extensions, MCP, Providers, Update and what was changed stand at the left, where tabs over the page had the last five a second time. What a setting does is told where a pointer rests on its row, and not on the phone. The settings as text are gone, as the file is that text. Twelve settings are read from `config.json` alone and are on no page: the numbers and the address of the classifier (`classifier.url`), how many language servers run (`lsp.maxServers`) and whether one file may have several (`lsp.multiServer`), and two that newer ones replaced (`classifier.approve`, `theme.toolColor`). `settings.json` still describes all of them.

Files lists each file once, in the tree, and marks the ones the chat changed; the list of the same files over the tree is gone. Tests filters by a press on the line that counts the failures. Nothing the model reads is changed.
