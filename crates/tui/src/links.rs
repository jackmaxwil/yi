//! A file a tool card names: its whole path, fitted to the row, linked from where it is drawn.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use ratatui::buffer::Cell;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use serde_json::Value;
use unicode_width::UnicodeWidthStr;

use crate::cell::{ToolCell, ToolStatus};
use crate::colors::Theme;

/// The card detail holding the whole paths a call named.
pub(crate) const KEY: &str = "linkTargets";

thread_local! {
    static TARGETS: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

/// Turns links on for the thread that renders and draws. Over SSH they stay off: a `file://`
/// link would name the reader's disk, not the one the session works on.
pub fn enable() {
    let remote = ["SSH_CONNECTION", "SSH_CLIENT", "SSH_TTY"]
        .iter()
        .any(|key| std::env::var_os(key).is_some_and(|value| !value.is_empty()));
    TARGETS.with(|targets| {
        if !remote {
            targets.borrow_mut().get_or_insert_default();
        }
    });
}

/// Records on a read, edit or write card the whole path of each file the call named, as `cwd`
/// resolves it; a scheme such as `yi://` is not a file and is left as written.
pub(crate) fn name_targets(details: &mut Value, tool: &str, args: &Value, cwd: &str) {
    if !matches!(tool, "read" | "edit" | "write") {
        return;
    }
    let patch = args
        .get("patch")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut raws = crate::transcript::patch_paths(patch);
    if raws.is_empty() {
        raws.extend(args.get("path").and_then(Value::as_str));
    }
    if raws.first().is_none_or(|raw| raw.contains("://")) {
        return;
    }
    let home = std::env::var("HOME").ok();
    let whole: Vec<Value> = raws
        .iter()
        .map(|raw| {
            let path = Path::new(cwd).join(yi_types::expand_tilde(raw, home.as_deref()));
            let path: PathBuf = path.components().collect();
            Value::String(path.to_string_lossy().into_owned())
        })
        .collect();
    if let Some(details) = details.as_object_mut() {
        details.insert(KEY.to_owned(), Value::Array(whole));
    }
}

fn first_target(row: &ToolCell) -> Option<(&str, usize)> {
    let all = row.details.get(KEY)?.as_array()?;
    Some((all.first()?.as_str()?, all.len().saturating_sub(1)))
}

/// `path` cut at the front to `room` columns, so the file name is what stays.
fn front_cut(path: &str, room: usize) -> String {
    if path.width() <= room {
        return path.to_owned();
    }
    let mut start = path.len();
    for (at, _) in path.char_indices().rev() {
        if path.get(at..).is_none_or(|tail| tail.width() >= room) {
            break;
        }
        start = at;
    }
    format!("…{}", path.get(start..).unwrap_or_default())
}

/// The subject of a card that names a file, in `room` columns, or up to `spare` on a row of its
/// own when the file name needs it: the whole path, else `short` if fitting, else cut at the front.
pub(crate) fn subject(
    row: &ToolCell,
    short: Option<&str>,
    (room, spare): (usize, usize),
    theme: &Theme,
    style: Style,
) -> Option<Vec<Span<'static>>> {
    let (path, more) = first_target(row)?;
    let more = match more {
        0 => String::new(),
        more => format!(" +{more} more"),
    };
    let name = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .width()
        .saturating_add(1);
    let room = room
        .saturating_sub(more.width())
        .max(name.min(spare))
        .max(2);
    let shown = match short.map(|short| short.strip_suffix(more.as_str()).unwrap_or(short)) {
        Some(short) if path.width() > room && short.width() <= room => short.to_owned(),
        _ => front_cut(path, room),
    };
    // A running card is redrawn every frame, and its file may not be there yet; a settled one is cached.
    let linked = match row.status {
        ToolStatus::Running => Style::default(),
        _ => link_style(path),
    };
    let mut spans = crate::cell::subject_spans(&row.name, &shown, theme, style);
    for span in &mut spans {
        span.style = span.style.patch(linked);
    }
    if !more.is_empty() {
        spans.push(Span::styled(more, style));
    }
    Some(spans)
}

/// Whether a click would open `path` as a document: an existing file the OS does not run.
fn opens_as_document(path: &str) -> bool {
    const LAUNCHED: [&str; 19] = [
        "terminal",
        "command",
        "tool",
        "webloc",
        "inetloc",
        "fileloc",
        "url",
        "desktop",
        "workflow",
        "scpt",
        "pkg",
        "jar",
        "dmg",
        "mpkg",
        "mobileconfig",
        "vncloc",
        "afploc",
        "ftploc",
        "applescript",
    ];
    let Ok(real) = std::fs::canonicalize(path) else {
        return false;
    };
    let launched = |path: &Path| {
        path.extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| LAUNCHED.contains(&ext.to_ascii_lowercase().as_str()))
    };
    if launched(Path::new(path)) || launched(&real) {
        return false;
    }
    real.metadata().is_ok_and(|meta| {
        #[cfg(unix)]
        let runs = std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o111 != 0;
        #[cfg(not(unix))]
        let runs = false;
        meta.is_file() && !runs
    })
}

/// Invariant: a link rides its span as an underline colour with no underline, so ratatui wraps,
/// measures and diffs the cell as the plain glyph it shows; the backend writes the escape.
fn link_style(path: &str) -> Style {
    TARGETS.with(|targets| {
        let mut targets = targets.borrow_mut();
        let Some(targets) = targets.as_mut().filter(|_| opens_as_document(path)) else {
            return Style::default();
        };
        let at = targets.iter().position(|held| held == path);
        let at = at.unwrap_or_else(|| {
            targets.push(path.to_owned());
            targets.len().saturating_sub(1)
        });
        let [_, r, g, b] = u32::try_from(at.saturating_add(1))
            .unwrap_or(0)
            .to_be_bytes();
        Style::default().underline_color(Color::Rgb(r, g, b))
    })
}

fn file_uri(path: &str) -> String {
    let mut uri = "file://".to_owned();
    for byte in path.bytes() {
        match byte {
            b'/' | b'-' | b'.' | b'_' | b'~' => uri.push(char::from(byte)),
            byte if byte.is_ascii_alphanumeric() => uri.push(char::from(byte)),
            byte => uri.push_str(&format!("%{byte:02X}")),
        }
    }
    uri
}

/// The `file://` address a drawn cell links to, if a card put one on it.
pub fn target_of(cell: &Cell) -> Option<String> {
    let Color::Rgb(r, g, b) = cell.underline_color else {
        return None;
    };
    if cell.modifier.contains(Modifier::UNDERLINED) {
        return None;
    }
    let at = usize::try_from(u32::from_be_bytes([0, r, g, b])).ok()?;
    TARGETS.with(|targets| {
        let targets = targets.borrow();
        targets
            .as_ref()?
            .get(at.checked_sub(1)?)
            .map(|path| file_uri(path))
    })
}
