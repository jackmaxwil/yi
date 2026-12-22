//! OSC 8 hyperlinks: every absolute path drawn on screen becomes a clickable link.

use std::cell::RefCell;
use std::collections::HashMap;

use ratatui::buffer::Buffer;

thread_local! {
    static PROSE_CWD: RefCell<String> = const { RefCell::new(String::new()) };
    static ALIASES: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

/// The working folder prose paths are resolved against for this frame, whose aliases start empty.
pub fn set_cwd(cwd: &str) {
    PROSE_CWD.with(|slot| *slot.borrow_mut() = cwd.to_owned());
    ALIASES.with(|slot| slot.borrow_mut().clear());
}

/// Links the text `shown` to `path` for this frame, for a row too narrow for the whole path.
pub fn alias(shown: &str, path: &str) {
    if !shown.is_empty() {
        ALIASES.with(|slot| slot.borrow_mut().push((shown.to_owned(), path.to_owned())));
    }
}

/// The URI and visible text of a cell [`decorate`] wrapped.
pub fn wrapper(symbol: &str) -> Option<(&str, &str)> {
    let body = symbol.strip_prefix("\x1b]8;;")?;
    body.strip_suffix("\x1b]8;;\x07")?.split_once('\x07')
}

fn prose_cwd() -> String {
    PROSE_CWD.with(|slot| slot.borrow().clone())
}

/// A relative path-like token in prose that names an existing file under the frame's cwd,
/// as its full absolute path. Only tokens the markdown layer already marked as paths reach it.
pub fn prose_path(word: &str) -> Option<String> {
    if word.is_empty() || word.starts_with('/') || (!word.contains('/') && !word.contains('.')) {
        return None;
    }
    let cwd = prose_cwd();
    if cwd.is_empty() {
        return None;
    }
    let full = yi_types::path::absolute(word, &cwd);
    let meta = std::fs::metadata(full.as_str()).ok()?;
    meta.is_file().then(|| full.as_str().to_owned())
}

/// An absolute path found in one row of text: first character index, length in chars, and the path.
pub struct Span {
    pub start: usize,
    pub len: usize,
    pub path: String,
    pub cut: bool,
}

fn path_char(c: char) -> bool {
    !c.is_whitespace()
        && !c.is_control()
        && !matches!(
            c,
            '(' | ')' | '[' | ']' | '{' | '}' | '"' | '\'' | ',' | ';' | ':' | '`'
        )
}

/// The absolute paths in `row`, including a token cut at the row's end (`cut`) so the caller
/// can join it with the next row before linking.
pub fn spans(row: &str, cut_at_edge: bool) -> Vec<Span> {
    let chars: Vec<char> = row.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars.get(i) != Some(&'/') || (i > 0 && chars.get(i - 1).copied().is_some_and(path_char))
        {
            i += 1;
            continue;
        }
        let start = i;
        while chars.get(i).copied().is_some_and(path_char) {
            i += 1;
        }
        let end = i;
        let text: String = chars.get(start..end).unwrap_or_default().iter().collect();
        let slashes = text.matches('/').count();
        let cut = cut_at_edge && end >= chars.len();
        if (cut && slashes >= 1) || (!cut && slashes >= 2 && text.len() > 1 && !text.ends_with('/'))
        {
            out.push(Span {
                start,
                len: end.saturating_sub(start),
                path: text,
                cut,
            });
        }
    }
    out
}

/// Whether the terminal runs on another machine over SSH: a `file://` link would name the
/// client's disk, not the machine the session works on, so paths stay text there.
pub fn remote_terminal() -> bool {
    static REMOTE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *REMOTE.get_or_init(|| {
        ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
            .iter()
            .any(|key| std::env::var_os(key).is_some_and(|value| !value.is_empty()))
    })
}

/// Whether the OS opens `path` by running it; such a path is shown full but never linked.
fn executable(path: &str) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

struct Row {
    /// Cells of the visible text, trimmed at both ends, with the char-to-cell map.
    text: String,
    cells: Vec<Option<usize>>,
}

fn rows_of(buffer: &Buffer) -> Vec<Row> {
    let area = buffer.area;
    let width = usize::from(area.width);
    let height = usize::from(area.height);
    let mut rows = Vec::with_capacity(height);
    for row in 0..height {
        let base = row.saturating_mul(width);
        let mut raw: Vec<(char, Option<usize>)> = Vec::with_capacity(width);
        for col in 0..width {
            let index = base.saturating_add(col);
            let symbol = buffer.content.get(index).map(|cell| cell.symbol());
            let mut chars = symbol.unwrap_or_default().chars();
            match (chars.next(), chars.next()) {
                (Some(one), None) => raw.push((one, Some(index))),
                _ => raw.push((' ', None)),
            }
        }
        let first = raw
            .iter()
            .position(|(c, _)| !c.is_whitespace())
            .unwrap_or(raw.len());
        let last = raw
            .iter()
            .rposition(|(c, _)| !c.is_whitespace())
            .map(|at| at.saturating_add(1))
            .unwrap_or(first);
        let slice = raw.get(first..last.max(first)).unwrap_or_default();
        rows.push(Row {
            text: slice.iter().map(|(c, _)| *c).collect(),
            cells: slice.iter().map(|(_, cell)| *cell).collect(),
        });
    }
    rows
}

/// How many places past a path token are tried for a longer file name, which bounds the stats.
const MAX_ENDS: usize = 32;

fn mark(c: char) -> bool {
    !c.is_alphanumeric() && !matches!(c, '/' | '_' | '-')
}

/// The longest prefix of `tail` naming a file or folder that covers the token of `token` bytes,
/// its trailing punctuation aside; `seen` stats each candidate once a frame.
fn existing_prefix(tail: &str, token: usize, seen: &mut HashMap<String, bool>) -> Option<String> {
    let floor = tail.get(..token)?.trim_end_matches(mark).len();
    let marks = tail.char_indices().filter(|(_, c)| mark(*c));
    let ends = marks.map(|(at, _)| at).chain(std::iter::once(tail.len()));
    let ends: Vec<usize> = ends.filter(|at| *at >= floor).take(MAX_ENDS).collect();
    ends.into_iter().rev().find_map(|end| {
        let path = tail.get(..end)?.trim_end();
        let found = match seen.get(path) {
            Some(found) => *found,
            None => {
                let found = std::fs::symlink_metadata(path).is_ok();
                seen.insert(path.to_owned(), found);
                found
            }
        };
        (found && path.len() > 1 && path.starts_with('/')).then(|| path.to_owned())
    })
}

/// Wraps every absolute path on screen in an OSC 8 `file://` link. A token cut at a row edge is
/// joined with the next row when that row continues it; otherwise it is a whole path on its
/// own and is linked whether or not the file exists (opening a missing path reports it).
pub fn decorate(buffer: &mut Buffer) {
    if remote_terminal() {
        return;
    }
    let rows = rows_of(buffer);
    let mut linked: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let mut checked: HashMap<String, bool> = HashMap::new();
    let mut seen: HashMap<String, bool> = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        let edge = index.saturating_add(1) < rows.len();
        for span in spans(&row.text, edge) {
            let Some(slice) = row.cells.get(span.start..) else {
                continue;
            };
            let mut cells: Vec<Option<usize>> = slice.to_vec();
            let mut path = span.path.clone();
            let mut tail = span.path.clone();
            let mut joined = false;
            if span.cut {
                cells.truncate(span.len);
                let mut at = index;
                while at.saturating_add(1) < rows.len() {
                    let Some(next) = rows.get(at + 1) else { break };
                    let take = next.text.chars().take_while(|c| path_char(*c)).count();
                    if take == 0 {
                        break;
                    }
                    tail.extend(next.text.chars().take(take));
                    joined = true;
                    cells.extend_from_slice(next.cells.get(..take).unwrap_or_default());
                    at += 1;
                    if take < next.text.chars().count() {
                        break;
                    }
                }
            }
            let rest = tail_after(&row.text, span.start.saturating_add(span.len));
            let spaced = !span.cut && rest.is_some_and(|rest| rest.starts_with(' '));
            if spaced {
                tail.push_str(rest.unwrap_or_default());
            }
            let found = (joined || spaced || span.path.ends_with(mark))
                .then(|| existing_prefix(&tail, span.path.len(), &mut seen))
                .flatten();
            let len = match found {
                Some(found) => {
                    path = found;
                    path.chars().count()
                }
                // A whole path that happens to end the row, with unrelated text after it.
                None if joined => continue,
                None => span.len,
            };
            cells.truncate(len);
            let cell_indices: Vec<usize> = cells.into_iter().flatten().collect();
            if cell_indices.len() != path.chars().count() {
                continue;
            }
            wrap(buffer, cell_indices, &path, &mut checked, &mut linked);
        }
        ALIASES.with(|slot| {
            for (shown, path) in slot.borrow().iter() {
                for (at, _) in row.text.match_indices(shown.as_str()) {
                    let after = at.saturating_add(shown.len());
                    let (Some(before), Some(rest)) = (row.text.get(..at), row.text.get(after..))
                    else {
                        continue;
                    };
                    if before.chars().next_back().is_some_and(path_char)
                        || rest.chars().next().is_some_and(path_char)
                    {
                        continue;
                    }
                    let start = before.chars().count();
                    let cells = row.cells.iter().skip(start).take(shown.chars().count());
                    let cells = cells.filter_map(|cell| *cell).collect();
                    wrap(buffer, cells, path, &mut checked, &mut linked);
                }
            }
        });
    }
}

/// Wraps `cells` in a link to `path`, unless the OS would run it.
fn wrap(
    buffer: &mut Buffer,
    cells: Vec<usize>,
    path: &str,
    checked: &mut HashMap<String, bool>,
    linked: &mut std::collections::HashSet<usize>,
) {
    let runs = *checked
        .entry(path.to_owned())
        .or_insert_with(|| executable(path));
    if runs {
        return;
    }
    let uri = yi_types::path::file_uri(&yi_types::path::AbsPath::from(path));
    for index in cells {
        if linked.contains(&index) {
            continue;
        }
        let Some(cell) = buffer.content.get_mut(index) else {
            continue;
        };
        let symbol = cell.symbol().to_owned();
        cell.set_symbol(&format!("\x1b]8;;{uri}\x07{symbol}\x1b]8;;\x07"));
        linked.insert(index);
    }
}

fn tail_after(text: &str, at: usize) -> Option<&str> {
    let byte = text.char_indices().nth(at)?.0;
    text.get(byte..)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_absolute_path_is_found_whole_and_a_cut_one_is_skipped() {
        let found = spans("read /work/api/src/lib.rs ok", false);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "/work/api/src/lib.rs");

        assert!(spans("and/or", false).is_empty(), "one slash is not a path");
        let cut = spans("read /work/api/src/very/long", true);
        assert_eq!(
            cut.len(),
            1,
            "a token at the row edge is a candidate to join"
        );
        assert!(cut[0].cut);
    }

    #[test]
    fn a_decorated_path_cell_carries_its_file_uri() {
        use ratatui::layout::Rect;
        let mut buffer = Buffer::empty(Rect::new(0, 0, 24, 1));
        buffer.set_string(
            0,
            0,
            "/work/api/src/lib.rs",
            ratatui::style::Style::default(),
        );
        decorate(&mut buffer);
        let uri = yi_types::path::file_uri(&yi_types::path::AbsPath::from("/work/api"));
        let cell = buffer.content[0].symbol().to_owned();
        assert!(
            cell.contains("\x1b]8;;file:///work/api"),
            "uri: {cell:?} {uri}"
        );
        assert!(
            cell.contains("/work/api"),
            "the glyph stays visible in the cell"
        );
    }

    fn scratch_path() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        std::env::temp_dir().join(format!(
            "yi-links-wrap-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn a_path_wrapped_over_two_rows_is_linked_once_whole() {
        use ratatui::layout::Rect;
        let existing = scratch_path();
        let name = existing.to_string_lossy().into_owned();
        let _ = std::fs::write(&existing, "x");
        let split = name
            .char_indices()
            .nth(name.chars().count() / 2)
            .map(|(at, _)| at)
            .unwrap_or(0);
        let (head, tail) = name.split_at(split);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 40, 2));
        buffer.set_string(0, 0, head, ratatui::style::Style::default());
        buffer.set_string(0, 1, tail, ratatui::style::Style::default());
        decorate(&mut buffer);
        let last = 40 + tail.chars().count().saturating_sub(1);
        let cell = buffer.content[last].symbol().to_owned();
        assert!(
            cell.contains(&yi_types::path::file_uri(&yi_types::path::AbsPath::from(
                name.as_str()
            ))),
            "linked: {cell:?}"
        );
        let _ = std::fs::remove_file(&existing);
    }

    #[test]
    fn a_control_character_cell_is_never_linked() {
        use ratatui::layout::Rect;
        let mut buffer = Buffer::empty(Rect::new(0, 0, 8, 1));
        buffer.set_string(0, 0, "/a/b/cd", ratatui::style::Style::default());
        buffer.content[4].set_symbol("\x1b");
        decorate(&mut buffer);
        let esc = buffer.content[4].symbol().to_owned();
        assert!(
            !esc.starts_with("\x1b]8;;"),
            "an ESC in a path is not linked: {esc:?}"
        );
    }

    #[test]
    fn a_path_with_a_space_is_linked_whole() {
        use ratatui::layout::Rect;
        let dir = std::env::temp_dir().join(format!("yi-links-space-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("My File.txt");
        let _ = std::fs::write(&file, "x");
        let name = file.to_string_lossy().into_owned();
        let line = format!("read {name} ok");
        let width = line.chars().count() + 2;
        let mut buffer = Buffer::empty(Rect::new(0, 0, u16::try_from(width).unwrap_or(200), 1));
        buffer.set_string(0, 0, line, ratatui::style::Style::default());
        decorate(&mut buffer);
        let uri = yi_types::path::file_uri(&yi_types::path::AbsPath::from(name.as_str()));
        let first = buffer.content[5].symbol().to_owned();
        assert!(first.contains(&uri), "linked whole: {first:?}");
        let last = buffer.content[5 + name.chars().count() - 1]
            .symbol()
            .to_owned();
        assert!(last.contains(&uri), "last cell linked: {last:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn punctuation_after_a_path_is_left_out_of_its_link() {
        use ratatui::layout::Rect;
        let file = scratch_path();
        let name = file.to_string_lossy().into_owned();
        let _ = std::fs::write(&file, "x");
        let uri = yi_types::path::file_uri(&yi_types::path::AbsPath::from(name.as_str()));
        let last = name.chars().count() - 1;
        for after in ["! ok", "!", "?! ok", ".", "!\nnext"] {
            let mut buffer = Buffer::empty(Rect::new(0, 0, 200, 2));
            for (y, line) in (0..).zip(format!("{name}{after}").lines()) {
                buffer.set_string(0, y, line, ratatui::style::Style::default());
            }
            decorate(&mut buffer);
            let end = buffer.content[last].symbol();
            assert!(end.contains(&format!("{uri}\x07")), "{after:?}: {end:?}");
            let mark = buffer.content[last + 1].symbol();
            assert!(!mark.contains("\x1b]8"), "{after:?} linked: {mark:?}");
        }
        let _ = std::fs::remove_file(&file);
    }

    #[test]
    fn the_search_for_a_longer_name_stops_at_its_cap_and_asks_once() {
        let dir = scratch_path();
        let _ = std::fs::create_dir_all(&dir);
        let head = format!("{}/a", dir.to_string_lossy());
        for (spaces, linked) in [(MAX_ENDS - 1, true), (MAX_ENDS, false)] {
            let name = format!("{head}{}", " b".repeat(spaces));
            let _ = std::fs::write(&name, "x");
            let mut seen = HashMap::new();
            let found = existing_prefix(&name, head.len(), &mut seen);
            assert_eq!(found.is_some(), linked, "{spaces} spaces");
            assert_eq!(seen.len(), if linked { 1 } else { MAX_ENDS }, "stats");
            let _ = std::fs::remove_file(&name);
            let again = existing_prefix(&name, head.len(), &mut seen);
            assert_eq!(again.is_some(), linked, "answered from this frame's cache");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
