//! A reply's `html` and `svg` fences as pictures in the solo transcript: their rows commit as
//! kitty placeholders, which a picture Moli draws fills wherever they have scrolled to.

use std::io::Write;
use std::sync::mpsc::{Receiver, Sender, channel};

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

/// Rows a picture takes under its header.
pub const ROWS: u16 = 12;
/// Pictures one reply draws; a later fence stays as its code.
const PER_REPLY: usize = 4;
const ID_BASE: u32 = 7900;
const IDS: u32 = 64;
const PLACEHOLDER: char = '\u{10EEEE}';
/// Kitty's row diacritics, row 0 first; a cell without one continues the row on its left.
const ROW_MARKS: [char; ROWS as usize] = [
    '\u{0305}', '\u{030D}', '\u{030E}', '\u{0310}', '\u{0312}', '\u{033D}', '\u{033E}', '\u{033F}',
    '\u{0346}', '\u{034A}', '\u{034B}', '\u{034C}',
];

type Drawn = (u32, u16, (usize, usize), Option<String>);

pub struct Visuals {
    pending: usize,
    sent: Sender<Drawn>,
    drawn: Receiver<Drawn>,
}

impl Default for Visuals {
    fn default() -> Self {
        let (sent, drawn) = channel();
        Self {
            pending: 0,
            sent,
            drawn,
        }
    }
}

/// `rows` rows of `cols` placeholder cells naming image `id` in their colour.
#[must_use]
pub fn placeholder_rows(lead: &str, id: u32, cols: u16, rows: u16) -> Vec<Line<'static>> {
    let [_, r, g, b] = id.to_be_bytes();
    let ink = Style::default().fg(Color::Rgb(r, g, b));
    (0..rows.min(ROWS))
        .map(|row| {
            let mark = ROW_MARKS
                .get(usize::from(row))
                .copied()
                .unwrap_or('\u{0305}');
            let mut cells = format!("{PLACEHOLDER}{mark}\u{0305}");
            cells.extend(std::iter::repeat_n(
                PLACEHOLDER,
                usize::from(cols.saturating_sub(1)),
            ));
            Line::from(vec![Span::raw(lead.to_owned()), Span::styled(cells, ink)])
        })
        .collect()
}

/// The image a fence's body is drawn as: the same body names the same image in every render.
#[must_use]
pub fn id_for(body: &str) -> u32 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    body.trim().hash(&mut hasher);
    ID_BASE.saturating_add(u32::try_from(hasher.finish() % u64::from(IDS)).unwrap_or(0))
}

/// Placeholder columns for a transcript `width` cells wide.
#[must_use]
pub fn cols(width: usize) -> u16 {
    u16::try_from(width.saturating_sub(4).min(100)).unwrap_or(80)
}

/// Whether the pinned Moli is installed, which pictures need.
#[must_use]
pub fn engine_ready() -> bool {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    home.is_some_and(|home| yi_runtime::plugin::ENGINE.installed(&home).is_some())
}

impl crate::app::App {
    /// Commits a header and placeholder rows under each visual fence of the reply that just
    /// ended, and asks Moli for each picture; with no kitty or no installed Moli, nothing.
    pub(crate) fn commit_visuals(&mut self, reply: &str) {
        self.scheduler.request();
        if !self.theme.visuals {
            return;
        }
        let cols = cols(
            self.content_width()
                .saturating_sub(crate::cell::gutter_cols()),
        );
        let (cell_w, cell_h) = crate::chrome::cell_pixels().unwrap_or((8, 16));
        let device = if cell_h >= 28 { 2 } else { 1 };
        let css = u32::try_from(usize::from(cols) * cell_w / device).unwrap_or(800);
        let fences: Vec<(&'static str, String)> = crate::markdown::chip_blocks(reply)
            .into_iter()
            .filter_map(|block| match block {
                crate::markdown::Block::Visual(mime, body) => Some((mime, body)),
                crate::markdown::Block::Shell(_) | crate::markdown::Block::File(_) => None,
            })
            .collect();
        for (mime, body) in fences
            .into_iter()
            .filter(|(_, body)| body.chars().count() <= yi_runtime::MAX_FENCE)
            .take(PER_REPLY)
        {
            let id = id_for(&body);
            let kind = if mime == "image/svg+xml" {
                "svg"
            } else {
                "html"
            };
            let head = format!("  ◆ {kind} visual");
            self.pending_commit
                .push(Line::styled(head, self.theme.dim_style()));
            self.pending_commit
                .extend(placeholder_rows("  ", id, cols, ROWS));
            self.visuals.pending = self.visuals.pending.saturating_add(1);
            let sent = self.visuals.sent.clone();
            std::thread::spawn(move || {
                let png = yi_runtime::visual_snapshot(mime, &body, css);
                let _ = sent.send((id, cols, (cell_w, cell_h), png));
            });
        }
    }
}

/// Sends each picture Moli finished as a virtual placement its placeholder rows display.
pub fn tick(app: &mut crate::app::App, out: &mut impl Write) {
    while let Ok((id, cols, cell, png)) = app.visuals.drawn.try_recv() {
        app.visuals.pending = app.visuals.pending.saturating_sub(1);
        if let Some(png) = png {
            let _ = transmit(out, id, natural(&png, cols, cell), &png);
        }
    }
    if app.visuals.pending > 0 {
        app.scheduler.request();
    }
}

/// The picture's own size in cells, at most the `cols` x [`ROWS`] its placeholders hold, so it
/// is drawn at its pixels from the top left rather than stretched over the whole block.
fn natural(png: &str, cols: u16, (cell_w, cell_h): (usize, usize)) -> (u16, u16) {
    let head = yi_types::image::strict_base64_head(png).unwrap_or_default();
    let side = yi_types::image::image_side("image/png", &head);
    let cells = |px: u32, cell: usize, cap: u16| {
        let n = usize::try_from(px).unwrap_or(0).div_ceil(cell.max(1));
        u16::try_from(n).unwrap_or(cap).clamp(1, cap)
    };
    let Some((w, h)) = side else {
        return (cols, ROWS);
    };
    let tall = u64::from(ROWS) * u64::try_from(cell_h).unwrap_or(16);
    let fit = |px: u32| match u64::from(h) > tall {
        true => u32::try_from(u64::from(px) * tall / u64::from(h.max(1))).unwrap_or(px),
        false => px,
    };
    (cells(fit(w), cell_w, cols), cells(fit(h), cell_h, ROWS))
}

fn transmit(
    out: &mut impl Write,
    id: u32,
    (cols, rows): (u16, u16),
    png: &str,
) -> std::io::Result<()> {
    let bytes = png.as_bytes();
    let mut chunks = bytes.chunks(4096).peekable();
    let mut first = true;
    while let Some(chunk) = chunks.next() {
        let more = u8::from(chunks.peek().is_some());
        if first {
            write!(
                out,
                "\x1b_Ga=T,U=1,f=100,q=2,i={id},c={cols},r={rows},m={more};"
            )?;
            first = false;
        } else {
            write!(out, "\x1b_Gm={more};")?;
        }
        out.write_all(chunk)?;
        write!(out, "\x1b\\")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with a row the terminal cannot place: the image id must ride the colour, each row
    /// its own diacritic on its first cell, and the row exactly `cols` placeholders wide.
    #[test]
    fn placeholder_rows_name_the_image_and_each_row() {
        let rows = placeholder_rows("  ", 7905, 5, 3);
        assert_eq!(rows.len(), 3);
        for (at, line) in rows.iter().enumerate() {
            let cells = &line.spans[1];
            assert_eq!(
                cells.style.fg,
                Some(Color::Rgb(0, 0x1e, 0xe1)),
                "7905 is 0x001EE1"
            );
            let text: Vec<char> = cells.content.chars().collect();
            assert_eq!(text.iter().filter(|c| **c == PLACEHOLDER).count(), 5);
            assert_eq!(text.get(1), ROW_MARKS.get(at));
        }
        let mut out = Vec::new();
        transmit(&mut out, 7905, (5, 12), &"A".repeat(5000)).unwrap_or_default();
        let said = String::from_utf8_lossy(&out);
        assert!(
            said.starts_with("\x1b_Ga=T,U=1,f=100,q=2,i=7905,c=5,r=12,m=1;"),
            "{said:.60}"
        );
        assert!(said.contains("\x1b_Gm=0;"));
    }
}
