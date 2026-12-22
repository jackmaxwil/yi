//! OSC 8 hyperlinks: every absolute path drawn on screen becomes a clickable link.

use std::cell::RefCell;

use ratatui::buffer::Buffer;

thread_local! {
    static PROSE_CWD: RefCell<String> = const { RefCell::new(String::new()) };
}

/// The working folder prose paths are resolved against for this frame.
pub fn set_cwd(cwd: &str) {
    PROSE_CWD.with(|slot| *slot.borrow_mut() = cwd.to_owned());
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

/// The longest prefix of `tail` that names an existing file or folder, spaces and punctuation
/// included, so a path like `/Users/me/My File.txt` is still linked whole. Only prefixes that
/// end before a space or punctuation, or at the end, are stat'ed.
fn existing_prefix(tail: &str) -> Option<String> {
    let stop = |c: char| {
        matches!(
            c,
            ' ' | ',' | '.' | ';' | ':' | ')' | ']' | '}' | '\'' | '"'
        )
    };
    let stops = tail.char_indices().filter(|(_, c)| stop(*c));
    let mut ends: Vec<usize> = stops.map(|(at, _)| at).collect();
    ends.push(tail.len());
    let mut tried = None;
    for end in ends.into_iter().rev() {
        let trimmed = tail.get(..end)?.trim_end_matches(stop);
        if tried == Some(trimmed.len()) || trimmed.chars().count() < 2 || !trimmed.starts_with('/')
        {
            continue;
        }
        tried = Some(trimmed.len());
        if std::fs::symlink_metadata(trimmed).is_ok() {
            return Some(trimmed.to_owned());
        }
    }
    None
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
    let mut checked: std::collections::HashMap<String, bool> = std::collections::HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        let edge = index.saturating_add(1) < rows.len();
        for span in spans(&row.text, edge) {
            let Some(slice) = row
                .cells
                .get(span.start..span.start.saturating_add(span.len))
            else {
                continue;
            };
            let mut cell_indices: Vec<usize> = slice.iter().filter_map(|cell| *cell).collect();
            let mut path = span.path.clone();
            if span.cut {
                let mut at = index;
                let mut tail = span.path.clone();
                let mut cells = cell_indices.clone();
                let mut joined = false;
                while at.saturating_add(1) < rows.len() {
                    let Some(next) = rows.get(at + 1) else { break };
                    let take = next.text.chars().take_while(|c| path_char(*c)).count();
                    if take == 0 {
                        break;
                    }
                    let piece: String = next.text.chars().take(take).collect();
                    tail.push_str(&piece);
                    joined = true;
                    if let Some(next_cells) = next.cells.get(..take) {
                        cells.extend(next_cells.iter().filter_map(|cell| *cell));
                    }
                    at += 1;
                    if take < next.text.chars().count() {
                        break;
                    }
                }
                if joined && cells.len() == tail.chars().count() {
                    if std::fs::symlink_metadata(&tail).is_ok() {
                        path = tail;
                        cell_indices = cells;
                    } else {
                        // A whole path that happens to end the row, with unrelated text after it.
                        continue;
                    }
                }
            } else if let Some(rest) = tail_after(&row.text, span.start.saturating_add(span.len))
                && rest.starts_with(' ')
                && let Some(found) = existing_prefix(&format!("{}{}", span.path, rest))
            {
                let extra = found.chars().count().saturating_sub(span.len);
                path = found;
                if let Some(cells) = row
                    .cells
                    .get(span.start..span.start.saturating_add(span.len.saturating_add(extra)))
                {
                    cell_indices = cells.iter().filter_map(|cell| *cell).collect();
                }
            }
            let runs = *checked
                .entry(path.clone())
                .or_insert_with(|| executable(&path));
            if cell_indices.len() != path.chars().count() || runs {
                continue;
            }
            let uri = yi_types::path::file_uri(&yi_types::path::AbsPath::from(path.as_str()));
            for index_cell in cell_indices {
                if linked.contains(&index_cell) {
                    continue;
                }
                let Some(cell) = buffer.content.get_mut(index_cell) else {
                    continue;
                };
                let symbol = cell.symbol().to_owned();
                cell.set_symbol(&format!("\x1b]8;;{uri}\x07{symbol}\x1b]8;;\x07"));
                linked.insert(index_cell);
            }
        }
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
    fn a_control_character_cell_is_not_mistaken_for_a_link() {
        use ratatui::layout::Rect;
        let mut buffer = Buffer::empty(Rect::new(0, 0, 8, 1));
        buffer.set_string(0, 0, "\x1b[31m", ratatui::style::Style::default());
        decorate(&mut buffer);
        let cell = buffer.content[0].symbol().to_owned();
        assert!(!cell.starts_with("\x1b]8;;"), "not a link: {cell:?}");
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
}
