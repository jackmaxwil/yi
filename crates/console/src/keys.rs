//! Binding model: ⌘ chords where the kitty protocol reports them, alt-chords
//! everywhere, a ctrl+b prefix table for terminals that eat alt. One vocabulary.

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::layout::Snap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    SplitRight,
    SplitDown,
    ClosePane,
    Zoom,
    FocusLeft,
    FocusRight,
    FocusUp,
    FocusDown,
    NewTab,
    NextTab,
    PrevTab,
    SelectTab(u8),
    NewSession,
    /// A new session in a worktree, a project or a folder picked in the palette.
    NewElsewhere,
    Navigator,
    ToggleZone,
    ScrollUp,
    ScrollDown,
    PageUp,
    PageDown,
    /// Resume the nth rail row into the focused pane.
    SelectSlot(u8),
    Quit,
    StopDaemon,
    Keys,
    ToggleSidebar,
    ToggleNotebook,
    ToggleDiff,
    OpenTerminal,
    OpenEditor,
    OpenBrowser,
    Search,
    Tests,
    OpenDebugger,
    Find,
    Save,
    Undo,
    Redo,
    /// The open file's timeline.
    Timeline,
    /// Who wrote the line the cursor is on.
    WhoWrote,
    Menu,
    Settings,
    Pin,
    /// The lists pane: findings, the last turn's trace, and logs.
    Records,
    /// Pick a chat in the palette to attach to this one's prompt.
    AttachChat,
    /// Start a comment on a line of the chat's Review.
    Comment,
    /// Move the focused panel to a zone of the screen.
    Snap(crate::layout::Snap),
    /// Language help on the file in the editor.
    Code(Code),
    /// ⌥⇧ with an arrow: the editor panel's other file, or the project's other place in the sidebar.
    Shift(Shift),
}

/// What is asked of the file's language server at the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    Complete,
    Explain,
    Definition,
    References,
    Rename,
    Fixes,
    Outline,
    Symbols,
    Problems,
    Format,
    /// Ends the folder's servers; the next question starts them again.
    Restart,
    /// The person's answer to whether the folder's own code may run for it.
    Trust(bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shift {
    FileBack,
    FileForward,
    ProjectUp,
    ProjectDown,
}

/// The prefix key: ctrl+b, held as a one-shot armed state by the caller.
pub fn is_prefix(key: &KeyEvent) -> bool {
    key.code == KeyCode::Char('b') && key.modifiers.contains(KeyModifiers::CONTROL)
}

/// Direct chords — alt everything, so plain typing always reaches the
/// composer. Digits jump to rail slots; tabs are `ctrl+b 1..9`.
pub fn direct(key: &KeyEvent) -> Option<Action> {
    if key.modifiers.contains(KeyModifiers::SUPER) {
        return super_chord(key);
    }
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    if !alt {
        return match key.code {
            KeyCode::Tab if !key.modifiers.contains(KeyModifiers::SHIFT) => {
                Some(Action::ToggleZone)
            }
            KeyCode::PageUp => Some(Action::PageUp),
            KeyCode::PageDown => Some(Action::PageDown),
            _ => None,
        };
    }
    let shifted = key.modifiers.contains(KeyModifiers::SHIFT);
    match key.code {
        KeyCode::Char('j' | 'J') if key.modifiers.contains(KeyModifiers::SHIFT) => {
            Some(Action::ToggleNotebook)
        }
        KeyCode::Char('t' | 'T') if key.modifiers.contains(KeyModifiers::SHIFT) => {
            Some(Action::Tests)
        }
        KeyCode::Char('v') => Some(Action::SplitRight),
        KeyCode::Char('s') => Some(Action::SplitDown),
        KeyCode::Char('x') => Some(Action::ClosePane),
        KeyCode::Char('z') => Some(Action::Zoom),
        KeyCode::Left if shifted => Some(Action::Shift(Shift::FileBack)),
        KeyCode::Right if shifted => Some(Action::Shift(Shift::FileForward)),
        KeyCode::Up if shifted => Some(Action::Shift(Shift::ProjectUp)),
        KeyCode::Down if shifted => Some(Action::Shift(Shift::ProjectDown)),
        KeyCode::Left => Some(Action::FocusLeft),
        KeyCode::Right => Some(Action::FocusRight),
        KeyCode::Up => Some(Action::FocusUp),
        KeyCode::Down => Some(Action::FocusDown),
        KeyCode::Char('t') => Some(Action::NewTab),
        KeyCode::Char(']') => Some(Action::NextTab),
        KeyCode::Char('[') => Some(Action::PrevTab),
        KeyCode::Char('a' | 'A') if shifted => Some(Action::AttachChat),
        KeyCode::Char('f' | 'F') if shifted => Some(Action::Records),
        KeyCode::Char('n' | 'N') if shifted => Some(Action::NewElsewhere),
        KeyCode::Char('n') => Some(Action::NewSession),
        KeyCode::Char('/') => Some(Action::Navigator),
        KeyCode::Char('k') => Some(Action::ScrollUp),
        KeyCode::Char('j') => Some(Action::ScrollDown),
        KeyCode::Char('q') => Some(Action::Quit),
        KeyCode::Char('b') => Some(Action::ToggleSidebar),
        KeyCode::Char('g') => Some(Action::ToggleDiff),
        KeyCode::Char('y') => Some(Action::OpenTerminal),
        KeyCode::Char('w') => Some(Action::OpenBrowser),
        KeyCode::Char('d') => Some(Action::OpenDebugger),
        KeyCode::Char('e') => Some(Action::OpenEditor),
        KeyCode::Char('h') => Some(Action::Timeline),
        KeyCode::Char('l') => Some(Action::WhoWrote),
        KeyCode::Char('f') => Some(Action::Search),
        KeyCode::Char('?') => Some(Action::Keys),
        KeyCode::Char('c') => Some(Action::Menu),
        KeyCode::Char(',') => Some(Action::Settings),
        KeyCode::Char('p') => Some(Action::Pin),
        KeyCode::Char('i') => Some(Action::Code(Code::Explain)),
        KeyCode::Char('o') => Some(Action::Code(Code::Definition)),
        KeyCode::Char('u') => Some(Action::Code(Code::References)),
        KeyCode::Char('r') => Some(Action::Code(Code::Rename)),
        KeyCode::Char('.') => Some(Action::Code(Code::Fixes)),
        KeyCode::Char('a') => Some(Action::Code(Code::Outline)),
        KeyCode::Char('m') => Some(Action::Code(Code::Symbols)),
        KeyCode::Char(digit @ '1'..='9') => {
            let n = u8::try_from(u32::from(digit).saturating_sub(u32::from('0'))).ok()?;
            Some(Action::SelectSlot(n))
        }
        _ => None,
    }
}

/// ⌘⌥⇧ with an arrow takes a half and ⌘⌥ with d, f or g a third, as Rectangle does with ⌃⌥. Ghostty
/// keeps ⌘⌥ arrows (`goto_split`) and ⌘D/F/G, so the arrows add ⇧ and the letters add ⌥.
fn snap_chord(key: &KeyEvent) -> Option<Snap> {
    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
    match (key.code, shift) {
        (KeyCode::Left, true) => Some(Snap::Left),
        (KeyCode::Right, true) => Some(Snap::Right),
        (KeyCode::Up, true) => Some(Snap::Top),
        (KeyCode::Down, true) => Some(Snap::Bottom),
        (KeyCode::Char(c), false) => match c.to_ascii_lowercase() {
            'd' => Some(Snap::LeftThird),
            'f' => Some(Snap::MiddleThird),
            'g' => Some(Snap::RightThird),
            _ => None,
        },
        _ => None,
    }
}

fn super_chord(key: &KeyEvent) -> Option<Action> {
    if key.modifiers.contains(KeyModifiers::ALT) {
        return snap_chord(key).map(Action::Snap);
    }
    let KeyCode::Char(c) = key.code else {
        return None;
    };
    let shift = key.modifiers.contains(KeyModifiers::SHIFT) || c.is_ascii_uppercase();
    let action = match (c.to_ascii_lowercase(), shift) {
        ('|', _) | ('\\', true) => Action::SplitDown,
        ('\\', false) => Action::SplitRight,
        ('x', false) => Action::ClosePane,
        ('m', true) => Action::Zoom,
        ('o', true) => Action::NewTab,
        ('n', true) => Action::NewSession,
        ('k', true) => Action::Pin,
        ('r', true) => Action::ToggleDiff,
        ('l', true) => Action::Find,
        ('u', true) => Action::Redo,
        ('p', false) => Action::Navigator,
        ('b', false) => Action::ToggleSidebar,
        ('i', false) => Action::ToggleNotebook,
        ('y', false) => Action::OpenTerminal,
        ('b', true) => Action::OpenBrowser,
        ('o', false) => Action::OpenEditor,
        ('s', false) => Action::Save,
        ('u', false) => Action::Undo,
        ('/', false) => Action::Keys,
        _ => return None,
    };
    Some(action)
}

/// The one-shot table after ctrl+b. Unbound keys simply disarm.
pub fn prefixed(key: &KeyEvent) -> Option<Action> {
    match key.code {
        KeyCode::Char('v') => Some(Action::SplitRight),
        KeyCode::Char('s') | KeyCode::Char('-') => Some(Action::SplitDown),
        KeyCode::Char('x') => Some(Action::ClosePane),
        KeyCode::Char('z') => Some(Action::Zoom),
        KeyCode::Left | KeyCode::Char('h') => Some(Action::FocusLeft),
        KeyCode::Right | KeyCode::Char('l') => Some(Action::FocusRight),
        KeyCode::Up | KeyCode::Char('k') => Some(Action::FocusUp),
        KeyCode::Down | KeyCode::Char('j') => Some(Action::FocusDown),
        KeyCode::Char('c') => Some(Action::NewTab),
        KeyCode::Char('n') => Some(Action::NextTab),
        KeyCode::Char('p') => Some(Action::PrevTab),
        KeyCode::Char('o') => Some(Action::NewSession),
        KeyCode::Char('g') => Some(Action::Navigator),
        KeyCode::Char('q') => Some(Action::Quit),
        KeyCode::Char('m') => Some(Action::Menu),
        KeyCode::Char(',') => Some(Action::Settings),
        KeyCode::Char(digit @ '1'..='9') => {
            let n = u8::try_from(u32::from(digit).saturating_sub(u32::from('0'))).ok()?;
            Some(Action::SelectTab(n))
        }
        _ => None,
    }
}

pub struct Chord {
    pub what: &'static str,
    pub alt: &'static str,
    pub cmd: &'static str,
    pub prefix: &'static str,
    pub action: Option<Action>,
}

impl Chord {
    pub fn key(&self, cmd: bool) -> &'static str {
        if cmd { self.cmd } else { self.alt }
    }
}

pub fn chord_for(action: Action, cmd: bool) -> &'static str {
    CHORDS
        .iter()
        .find(|chord| chord.action == Some(action))
        .map_or("", |chord| chord.key(cmd))
}

const fn chord(
    what: &'static str,
    alt: &'static str,
    cmd: &'static str,
    prefix: &'static str,
    action: Option<Action>,
) -> Chord {
    Chord {
        what,
        alt,
        cmd,
        prefix,
        action,
    }
}

const fn code(what: &'static str, key: &'static str, ask: Code) -> Chord {
    chord(what, key, key, "", Some(Action::Code(ask)))
}

pub const CHORDS: [Chord; 53] = [
    chord("command palette", "⌥/", "⌘P", "g", Some(Action::Navigator)),
    chord("new session", "⌥n", "⌘⇧N", "o", Some(Action::NewSession)),
    chord(
        "new session in a worktree or folder",
        "⌥⇧N",
        "⌥⇧N",
        "",
        Some(Action::NewElsewhere),
    ),
    chord("jump to rail slot 1..9", "⌥1..9", "⌥1..9", "", None),
    chord("split right", "⌥v", "⌘\\", "v", Some(Action::SplitRight)),
    chord("split down", "⌥s", "⌘⇧\\", "s", Some(Action::SplitDown)),
    chord("close pane", "⌥x", "⌘X", "x", Some(Action::ClosePane)),
    chord("zoom pane", "⌥z", "⌘⇧M", "z", Some(Action::Zoom)),
    chord(
        "menu for the pane or session",
        "⌥c",
        "⌥c",
        "m",
        Some(Action::Menu),
    ),
    chord("focus pane", "⌥←→↑↓", "⌥←→↑↓", "h j k l", None),
    chord(
        "notebook pane",
        "⌥⇧J",
        "⌘I",
        "",
        Some(Action::ToggleNotebook),
    ),
    chord("review pane", "⌥g", "⌘⇧R", "", Some(Action::ToggleDiff)),
    chord(
        "comment on a changed line",
        "↵ in review",
        "↵ in review",
        "",
        Some(Action::Comment),
    ),
    chord(
        "terminal pane in the session's directory",
        "⌥y",
        "⌘Y",
        "",
        Some(Action::OpenTerminal),
    ),
    chord(
        "open a file in a pane",
        "⌥e",
        "⌘O",
        "",
        Some(Action::OpenEditor),
    ),
    chord(
        "editor: save, find, undo, redo",
        "ctrl+s · ⌥/ / · ctrl+z · ctrl+r",
        "⌘S ⌘⇧L ⌘U ⌘⇧U",
        "",
        None,
    ),
    chord(
        "timeline of the open file",
        "⌥h",
        "⌥h",
        "",
        Some(Action::Timeline),
    ),
    chord(
        "who wrote this line",
        "⌥l",
        "⌥l",
        "",
        Some(Action::WhoWrote),
    ),
    chord(
        "sidebar: rail, full or hidden",
        "⌥b",
        "⌘B",
        "",
        Some(Action::ToggleSidebar),
    ),
    chord(
        "new tab · next · previous",
        "⌥t ⌥] ⌥[",
        "⌘⇧O",
        "c n p 1..9",
        Some(Action::NewTab),
    ),
    chord(
        "leave; the daemon keeps running",
        "⌥q · ctrl+c ctrl+c",
        "⌥q · ctrl+c ctrl+c",
        "q",
        Some(Action::Quit),
    ),
    chord(
        "stop the daemon and quit",
        "",
        "",
        "",
        Some(Action::StopDaemon),
    ),
    chord(
        "findings, trace and logs",
        "⌥⇧F",
        "⌥⇧F",
        "",
        Some(Action::Records),
    ),
    chord(
        "add another chat to the prompt",
        "⌥⇧A",
        "⌥⇧A",
        "",
        Some(Action::AttachChat),
    ),
    chord("browser pane", "⌥w", "⌘⇧B", "", Some(Action::OpenBrowser)),
    chord("tests, run and read", "⌥⇧T", "⌥⇧T", "", Some(Action::Tests)),
    chord(
        "search files, and replace",
        "⌥f",
        "⌥f",
        "",
        Some(Action::Search),
    ),
    chord(
        "debugger pane: debug a file or program",
        "⌥d",
        "⌥d",
        "",
        Some(Action::OpenDebugger),
    ),
    chord(
        "debug: continue, over, into, out · breakpoint in a file",
        "F5 F10 F11 ⇧F11 · F9",
        "F5 F10 F11 ⇧F11 · F9",
        "",
        None,
    ),
    chord("settings", "⌥,", "⌥,", ",", Some(Action::Settings)),
    chord("all keys, in settings", "⌥?", "⌘/", "", Some(Action::Keys)),
    chord(
        "pin or unpin the session",
        "⌥p",
        "⌘⇧K",
        "",
        Some(Action::Pin),
    ),
    chord("move panel to a half", "⌘⌥⇧←→↑↓", "⌘⌥⇧←→↑↓", "", None),
    chord(
        "move panel to a third",
        "⌘⌥D ⌘⌥F ⌘⌥G",
        "⌘⌥D ⌘⌥F ⌘⌥G",
        "",
        None,
    ),
    chord("previous or next file tab", "⌥⇧←→", "⌥⇧←→", "", None),
    chord("move a project up or down", "⌥⇧↑↓", "⌥⇧↑↓", "", None),
    chord(
        "chat: cycle normal · thinking · verbose",
        "ctrl+o",
        "ctrl+o",
        "",
        None,
    ),
    chord("chat: hide or show the HUD", "ctrl+t", "ctrl+t", "", None),
    chord(
        "sidebar: ? needs you · ◐ working · ● done, unseen · ○ idle · ! stuck · ✕ failed",
        "",
        "",
        "",
        None,
    ),
    chord(
        "status: ≥$ is a lower bound; a reply came back without its usage",
        "",
        "",
        "",
        None,
    ),
    code("code: show what it is", "⌥i", Code::Explain),
    code("code: go to definition", "⌥o", Code::Definition),
    code("code: find references", "⌥u", Code::References),
    code("code: rename", "⌥r", Code::Rename),
    code("code: quick fix", "⌥.", Code::Fixes),
    code("code: outline of the file", "⌥a", Code::Outline),
    code("code: go to a symbol by name", "⌥m", Code::Symbols),
    code("code: problems of the file", "", Code::Problems),
    code("code: restart language servers", "", Code::Restart),
    code("code: completions", "ctrl+space", Code::Complete),
    code("code: format the file or selection", "", Code::Format),
    code(
        "code: run this folder's code for more help",
        "",
        Code::Trust(true),
    ),
    code("code: keep this folder's code off", "", Code::Trust(false)),
];

/// The editor's own keys, with ⌘ and in a terminal that keeps ⌘ for itself.
pub(crate) const EDITOR: [(&str, &str, &str); 7] = [
    ("⌘S", "ctrl+s", "save"),
    ("⌘⇧L", "⌥/ /", "find"),
    ("⌘U", "ctrl+z", "undo"),
    ("⌘⇧U", "ctrl+r", "redo"),
    ("⌥h", "⌥h", "timeline"),
    ("⌥l", "⌥l", "who wrote it"),
    ("⌥c", "⌥c", "code help"),
];

/// One hint-row key and its drop rank: the row sheds the lowest rank first, whole,
/// and `KEEP` never. The prefix row sheds `g palette` first: `⌥/` already names it.
type Hint = (&'static str, u8);
const KEEP: u8 = u8::MAX;

const PREFIX_HINTS: [Hint; 10] = [
    ("PREFIX ", KEEP),
    ("v split│", 7),
    ("s split─", 6),
    ("x close", 5),
    ("z zoom", 4),
    ("h/j/k/l focus", 3),
    ("c tab", 2),
    ("1..9 tab", 1),
    ("g palette", 0),
    ("q leave", KEEP),
];
const HINTS: [(Action, &str, u8); 8] = [
    (Action::Navigator, "command palette", 6),
    (Action::NewSession, "new session", 5),
    (Action::ToggleSidebar, "sidebar", 3),
    (Action::ToggleNotebook, "notebook", 2),
    (Action::Search, "search", 1),
    (Action::Tests, "tests", 0),
    (Action::ToggleDiff, "diff", 4),
    (Action::Keys, "keys", KEEP),
];

/// The hint row, indented three cells, that fits `width` cells: keys drop whole, by
/// rank, never cut mid-key.
pub fn hint(prefix_armed: bool, cmd: bool, width: usize) -> String {
    let sep = hint_sep(prefix_armed);
    let kept: Vec<String> = hint_items(prefix_armed, cmd, width)
        .into_iter()
        .map(|(text, _)| text)
        .collect();
    format!("   {}", kept.join(sep))
}

pub fn hint_sep(prefix_armed: bool) -> &'static str {
    if prefix_armed { " " } else { "   " }
}

/// The chord and the word one action's hint reads, so the hint row and the header cannot drift.
pub(crate) fn hint_parts(action: Action, cmd: bool) -> (&'static str, &'static str) {
    let what = HINTS
        .iter()
        .find(|(hinted, ..)| *hinted == action)
        .map_or("", |(_, what, _)| *what);
    (chord_for(action, cmd), what)
}

pub(crate) fn hint_label(action: Action, cmd: bool) -> String {
    let (chord, what) = hint_parts(action, cmd);
    format!("{chord} {what}")
}

/// The keys [`hint`] keeps, each with the action a press on it runs; the prefix row has none.
pub fn hint_items(prefix_armed: bool, cmd: bool, width: usize) -> Vec<(String, Option<Action>)> {
    let items: Vec<(String, Option<Action>, u8)> = if prefix_armed {
        PREFIX_HINTS
            .iter()
            .map(|(text, rank)| ((*text).to_owned(), None, *rank))
            .collect()
    } else {
        HINTS
            .iter()
            .map(|(action, .., rank)| (hint_label(*action, cmd), Some(*action), *rank))
            .collect()
    };
    let mut floor = 0;
    loop {
        let kept: Vec<(String, Option<Action>)> = items
            .iter()
            .filter(|(_, _, rank)| *rank >= floor)
            .map(|(text, action, _)| (text.clone(), *action))
            .collect();
        let texts: Vec<&str> = kept.iter().map(|(text, _)| text.as_str()).collect();
        let row = format!("   {}", texts.join(hint_sep(prefix_armed)));
        if floor == KEEP || ratatui::text::Line::raw(row.as_str()).width() <= width {
            return kept;
        }
        floor += 1;
    }
}

#[cfg(test)]
mod hint_tests {
    use super::hint;

    #[test]
    fn the_row_drops_whole_keys_by_rank_to_fit() {
        let full = "   ⌥/ command palette   ⌥n new session   ⌥b sidebar   ⌥⇧J notebook   ⌥g diff   ⌥? keys";
        let no_notebook = "   ⌥/ command palette   ⌥n new session   ⌥b sidebar   ⌥g diff   ⌥? keys";
        let cases = [
            (false, false, 86, full),
            (false, false, 85, no_notebook),
            (false, false, 71, no_notebook),
            (
                false,
                false,
                70,
                "   ⌥/ command palette   ⌥n new session   ⌥g diff   ⌥? keys",
            ),
            (false, false, 0, "   ⌥? keys"),
            (
                false,
                true,
                63,
                "   ⌘P command palette   ⌘⇧N new session   ⌘⇧R diff   ⌘/ keys",
            ),
            (true, false, 18, "   PREFIX  q leave"),
        ];
        for (armed, cmd, width, want) in cases {
            assert_eq!(
                hint(armed, cmd, width),
                want,
                "armed {armed} cmd {cmd} width {width}"
            );
        }
    }
}
