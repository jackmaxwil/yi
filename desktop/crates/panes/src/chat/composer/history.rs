//! Prompt history, as the terminal's composer keeps it: Up in an empty box walks back through
//! the thread's own prompts and Down forward, and Ctrl-R searches them (reverse-i-search).

use std::collections::HashSet;

use rune::{Chord, ChordKey, ChordMod, El, Key, KeyEvent, Mods, Tx, text};
use yd_core::ids::PaneId;
use yd_core::reduce::said::Block;
use yd_core::reduce::threads::Thread;
use yd_core::tokens::Tokens;
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{META, colour};
use yd_ui::win::Win;

use crate::chat::pane::shown;

/// Where the box stands in the history: the entry Up put there, and an open search.
#[derive(Default)]
pub struct Recall {
    /// The entry's place in [`prompts`] and its words: an edit to them ends the walk.
    walk: Option<(usize, String)>,
    search: Option<Search>,
}

struct Search {
    /// The draft before the search, put back when it is cancelled.
    original: String,
    query: String,
    /// The shown match's place among [`matches`], newest first.
    hit: Option<usize>,
}

/// What the thread's user typed to open each turn, oldest first, without what was attached.
pub(crate) fn prompts(thread: &Thread) -> Vec<String> {
    let messages = &thread.transcript.messages;
    let turns = thread.transcript.turns();
    let said = turns
        .iter()
        .filter_map(|turn| messages.get(turn.first)?.said());
    let typed = said.filter(|said| said.user).map(|said| {
        let words = said.blocks.iter().filter_map(|block| match block {
            Block::Text(words) => Some(words.as_str()),
            Block::Thinking(_) | Block::Call(_) => None,
        });
        let whole: String = words.collect();
        // The server stores what was attached as addresses after the words typed.
        let typed = whole.split(" yi://").next().unwrap_or_default();
        typed.trim().to_owned()
    });
    typed.filter(|words| !words.is_empty()).collect()
}

/// The places in `prompts` that hold `query`, any case, newest first and each text once.
fn matches(prompts: &[String], query: &str) -> Vec<usize> {
    let needle = query.to_lowercase();
    let mut seen = HashSet::new();
    let found = prompts.iter().enumerate().rev();
    let found = found.filter(|(_, said)| said.to_lowercase().contains(&needle));
    found
        .filter(|(_, said)| seen.insert(said.as_str()))
        .map(|(at, _)| at)
        .collect()
}

/// The reverse-i-search line over the box while a search is open, in the terminal's words.
pub fn line(pane: &PaneCx<'_>) -> Option<String> {
    let search = pane.state::<Recall>()?.search.as_ref()?;
    Some(match (&search.hit, search.query.is_empty()) {
        (_, true) => "reverse-i-search".to_owned(),
        (None, false) => format!("failing reverse-i-search: {}", search.query),
        (Some(_), false) => format!("reverse-i-search: {}", search.query),
    })
}

pub(super) fn row(tokens: &Tokens, key: &str, said: &str) -> El {
    text(said.to_owned())
        .key(format!("{key}.composer.search"))
        .font(META)
        .color(colour(tokens.dim))
        .truncate()
}

/// Forgets the walk and any search: the box was sent or cleared.
pub(super) fn forget(win: &mut Win, pane: PaneId) {
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(recall) = hub.panes.get_mut::<Recall>(Some(pane))
    {
        *recall = Recall::default();
    }
}

/// Puts `words` in the box, the caret at their end, and hands them to the hub.
pub(super) fn put(win: &mut Win, pane: PaneId, words: &str) {
    let draft = super::edit(win, pane);
    draft.replace_text(words.to_owned());
    draft.set_caret(words.len());
    super::sync(win, pane);
}

/// Runs `f` on the pane's recall and the shown thread's prompts; none without a thread.
fn with<T>(win: &Win, pane: PaneId, f: impl FnOnce(&mut Recall, &[String]) -> T) -> Option<T> {
    let mut hub = win.hub.try_borrow_mut().ok()?;
    let prompts = prompts(shown(&hub, pane)?);
    let recall = hub.panes.get_mut::<Recall>(Some(pane))?;
    Some(f(recall, &prompts))
}

pub(super) fn ctrl(event: &KeyEvent, tx: &Tx, letter: char) -> bool {
    let chord = Chord::new(ChordKey::Char(letter)).with(ChordMod::Ctrl);
    chord.matches_tx(event, tx)
}

/// Up, Down and Ctrl-R in the thread's composer; true when the key was the history's.
pub(super) fn key(win: &mut Win, tx: &Tx, pane: PaneId, event: &KeyEvent) -> bool {
    let hub = win.hub.try_borrow().ok();
    let open = hub
        .as_ref()
        .and_then(|hub| hub.panes.get::<Recall>(Some(pane)));
    let open = open.is_some_and(|recall| recall.search.is_some());
    drop(hub);
    if open {
        return searching(win, tx, pane, event);
    }
    let typed = super::edit(win, pane).text.clone();
    if ctrl(event, tx, 'r') {
        let begin = |recall: &mut Recall, _: &[String]| {
            recall.search = Some(Search {
                original: typed.clone(),
                query: String::new(),
                hit: None,
            });
        };
        return with(win, pane, begin).is_some();
    }
    let plain = event.mods == Mods::default();
    let up = match event.key {
        Key::Up if plain => true,
        Key::Down if plain => false,
        _ => return false,
    };
    let walk = |recall: &mut Recall, prompts: &[String]| {
        let walking = recall.walk.as_ref().filter(|(_, shown)| *shown == typed);
        let next = match (walking.map(|(at, _)| *at), up) {
            (None, true) if typed.is_empty() => prompts.len().checked_sub(1),
            (None, _) => return None,
            (Some(at), true) => Some(at.saturating_sub(1)),
            (Some(at), false) => Some(at.saturating_add(1)).filter(|at| *at < prompts.len()),
        };
        let words = next.and_then(|at| prompts.get(at)).cloned();
        recall.walk = next.zip(words.clone());
        Some(words.unwrap_or_default())
    };
    let Some(words) = with(win, pane, walk).flatten() else {
        return false;
    };
    put(win, pane, &words);
    true
}

enum Act {
    Older,
    Newer,
    Pop,
    Push(String),
    Take,
    Cancel,
}

/// A key while the search is open: it edits the query, steps between matches, takes the
/// match (Return) or puts the draft back (Esc). The Mac's ⌘ shortcuts still go through.
fn searching(win: &mut Win, tx: &Tx, pane: PaneId, event: &KeyEvent) -> bool {
    if event.mods.cmd && !event.mods.ctrl {
        return false;
    }
    let plain = !event.mods.ctrl && !event.mods.alt;
    let act = match &event.key {
        _ if ctrl(event, tx, 'r') => Act::Older,
        _ if ctrl(event, tx, 's') => Act::Newer,
        _ if ctrl(event, tx, 'h') => Act::Pop,
        Key::Up => Act::Older,
        Key::Down => Act::Newer,
        Key::Backspace => Act::Pop,
        Key::Enter => Act::Take,
        Key::Escape => Act::Cancel,
        Key::Text(typed) if plain && !typed.chars().any(char::is_control) => {
            Act::Push(typed.clone())
        }
        _ => return true,
    };
    if let Some(words) = with(win, pane, |recall, prompts| step(recall, prompts, act)).flatten() {
        put(win, pane, &words);
    }
    true
}

/// What the box shows after `act`: the match, or the draft from before; none to leave it.
fn step(recall: &mut Recall, prompts: &[String], act: Act) -> Option<String> {
    let search = recall.search.as_mut()?;
    match act {
        Act::Take => {
            search.hit?;
            recall.search = None;
            return None;
        }
        Act::Cancel => {
            let original = std::mem::take(&mut search.original);
            recall.search = None;
            return Some(original);
        }
        Act::Older | Act::Newer if search.query.is_empty() => return None,
        Act::Older | Act::Newer => {
            let last = matches(prompts, &search.query).len().checked_sub(1)?;
            search.hit = Some(match (search.hit, matches!(act, Act::Older)) {
                (None, _) => 0,
                (Some(at), true) => at.saturating_add(1).min(last),
                (Some(at), false) => at.saturating_sub(1),
            });
        }
        Act::Pop => {
            search.query.pop();
            search.hit = None;
        }
        Act::Push(typed) => {
            search.query.push_str(&typed);
            search.hit = None;
        }
    }
    let found = matches(prompts, &search.query);
    if search.hit.is_none() && !search.query.is_empty() && !found.is_empty() {
        search.hit = Some(0);
    }
    let shown = search.hit.and_then(|at| found.get(at));
    let preview = shown.and_then(|at| prompts.get(*at)).cloned();
    Some(preview.unwrap_or_else(|| search.original.clone()))
}

/// A search for `query` opened over `prompts` from an empty box, and what the box shows then:
/// how a scene draws the search the keys open.
pub(crate) fn opened(recall: &mut Recall, prompts: &[String], query: &str) -> Option<String> {
    recall.search = Some(Search {
        original: String::new(),
        query: String::new(),
        hit: None,
    });
    step(recall, prompts, Act::Push(query.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::matches;

    #[test]
    fn a_search_finds_newest_first_each_text_once_in_any_case() {
        let said = ["fix the tests", "ship it", "fix the tests", "Fix it"];
        let prompts: Vec<String> = said.iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(matches(&prompts, "FIX"), vec![3, 2]);
        assert_eq!(matches(&prompts, "nothing"), Vec::<usize>::new());
    }
}
