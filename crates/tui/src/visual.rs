//! A reply's `html` and `svg` fences as pictures in the solo transcript: their rows commit as
//! kitty placeholders, which a picture Moli draws fills wherever they have scrolled to.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::Write;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

/// Rows a picture takes under its header.
pub const ROWS: u16 = 12;
/// Moli processes drawing at once; a session replay with many pictures queues the rest.
const RUNNING: usize = 4;
const ID_BASE: u32 = 7900;
/// The placeholder's foreground colour carries the image id, so an id fits in 24 bits.
const ID_MAX: u32 = 0x00FF_FFFF;
const PLACEHOLDER: char = '\u{10EEEE}';
/// Kitty's row diacritics, row 0 first; a cell without one continues the row on its left.
const ROW_MARKS: [char; ROWS as usize] = [
    '\u{0305}', '\u{030D}', '\u{030E}', '\u{0310}', '\u{0312}', '\u{033D}', '\u{033E}', '\u{033F}',
    '\u{0346}', '\u{034A}', '\u{034B}', '\u{034C}',
];

/// Invariant: one id per distinct body for the whole process, since kitty replaces an image
/// whose id is reused and an older picture in history would show the newer one.
static IMAGES: Mutex<BTreeMap<u64, u32>> = Mutex::new(BTreeMap::new());

type Drawn = (u32, u16, (usize, usize), Option<String>);

struct Job {
    id: u32,
    mime: &'static str,
    body: String,
    css: u32,
    scale: u32,
    cols: u16,
    cell: (usize, usize),
}

pub struct Visuals {
    running: usize,
    queue: VecDeque<Job>,
    requested: BTreeSet<u32>,
    sent: Sender<Drawn>,
    drawn: Receiver<Drawn>,
}

impl Default for Visuals {
    fn default() -> Self {
        let (sent, drawn) = channel();
        Self {
            running: 0,
            queue: VecDeque::new(),
            requested: BTreeSet::new(),
            sent,
            drawn,
        }
    }
}

impl Visuals {
    fn start(&mut self) {
        while self.running < RUNNING {
            let Some(job) = self.queue.pop_front() else {
                return;
            };
            self.running = self.running.saturating_add(1);
            let sent = self.sent.clone();
            std::thread::spawn(move || {
                let png = yi_runtime::visual_snapshot(job.mime, &job.body, job.css, job.scale);
                let _ = sent.send((job.id, job.cols, job.cell, png));
            });
        }
    }

    fn busy(&self) -> bool {
        self.running > 0 || !self.queue.is_empty()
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
    let mut images = IMAGES.lock().unwrap_or_else(PoisonError::into_inner);
    let next = u32::try_from(images.len()).unwrap_or(u32::MAX);
    *images
        .entry(hasher.finish())
        .or_insert_with(|| ID_BASE.saturating_add(next).min(ID_MAX))
}

/// Placeholder columns for a transcript `width` cells wide.
#[must_use]
pub fn cols(width: usize) -> u16 {
    u16::try_from(width.saturating_sub(4).min(100)).unwrap_or(80)
}

/// Whether the pinned Moli is installed, which pictures need.
#[must_use]
pub fn engine_ready() -> bool {
    crate::theme_file::home()
        .is_some_and(|home| yi_runtime::plugin::ENGINE.installed(&home).is_some())
}

impl crate::app::App {
    /// Queues Moli's picture of each html or svg fence in markdown just committed, whose rows
    /// already hold its placeholders; a picture already drawn is not drawn again.
    pub(crate) fn commit_visuals(&mut self, markdown: &str) {
        if !self.theme.visuals {
            return;
        }
        let cols = cols(
            self.content_width()
                .saturating_sub(crate::cell::gutter_cols()),
        );
        let cell = crate::chrome::cell_pixels().unwrap_or((8, 16));
        let scale = crate::chrome::device_scale(cell);
        let per_css = usize::try_from(scale).unwrap_or(1).max(1);
        let css = u32::try_from(usize::from(cols) * cell.0 / per_css).unwrap_or(800);
        for block in crate::markdown::chip_blocks(markdown) {
            let crate::markdown::Block::Visual(mime, body) = block else {
                continue;
            };
            let id = id_for(&body);
            if body.chars().count() > yi_runtime::MAX_FENCE || !self.visuals.requested.insert(id) {
                continue;
            }
            let job = Job {
                id,
                mime,
                body,
                css,
                scale,
                cols,
                cell,
            };
            self.visuals.queue.push_back(job);
        }
        self.visuals.start();
        self.scheduler.request();
    }

    /// Invariant: a picture's rows name the image its whole body is drawn as, so with pictures on
    /// nothing commits from an html or svg fence's opener until the fence closes.
    pub(crate) fn held(&self, shown: usize) -> usize {
        if !self.theme.visuals {
            return shown;
        }
        let source = self.live_markdown.get(..shown).unwrap_or_default();
        let mut at = self.live_cut;
        for line in source.get(at..).unwrap_or_default().split_inclusive('\n') {
            let opener = line.trim_start();
            let info = opener.trim_start_matches(['`', '~']);
            let fence = opener.len().saturating_sub(info.len()) >= 3;
            let visual = crate::markdown::visual(info.trim()).is_some();
            if line.ends_with('\n') && fence && visual && crate::markdown::holds(source, at) {
                return at;
            }
            at = at.saturating_add(line.len());
        }
        shown
    }
}

/// Sends each picture Moli finished as a virtual placement its placeholder rows display; one
/// that failed is drawn again the next time its fence commits.
pub fn tick(app: &mut crate::app::App, out: &mut impl Write) {
    while let Ok((id, cols, cell, png)) = app.visuals.drawn.try_recv() {
        app.visuals.running = app.visuals.running.saturating_sub(1);
        match png {
            Some(png) => {
                let _ = show(out, id, natural(&png, cols, cell), &png);
            }
            None => {
                app.visuals.requested.remove(&id);
            }
        }
    }
    app.visuals.start();
    if app.visuals.busy() {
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
        u16::try_from(n).unwrap_or(cap).clamp(1, cap.max(1))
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

/// Invariant: a byte outside base64 could end the escape and start another, so only strict
/// base64 is sent; the placement is virtual, shown by the placeholder cells alone.
fn show(out: &mut impl Write, id: u32, (cols, rows): (u16, u16), png: &str) -> std::io::Result<()> {
    if !yi_types::image::is_strict_base64(png) {
        return Ok(());
    }
    crate::orb::kitty::transmit_base64(out, id, png, "f=100")?;
    write!(out, "\x1b_Ga=p,U=1,i={id},c={cols},r={rows},q=2\x1b\\")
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
        show(&mut out, 7905, (5, 12), &"A".repeat(5000)).unwrap_or_default();
        let said = String::from_utf8_lossy(&out);
        assert!(said.starts_with("\x1b_Gf=100,a=t,i=7905,"), "{said:.60}");
        assert!(
            said.ends_with("\x1b_Ga=p,U=1,i=7905,c=5,r=12,q=2\x1b\\"),
            "{said:.60}"
        );
    }

    /// Dies with an older picture in history showing a newer one: two bodies sharing an id, or
    /// one body given two ids when several threads first draw it at once.
    #[test]
    fn each_body_keeps_one_id_and_no_two_bodies_share_one() {
        let body = "<svg id=each-body-keeps-one-id/>";
        let ids: Vec<u32> = std::thread::scope(|scope| {
            let running: Vec<_> = (0..8).map(|_| scope.spawn(|| id_for(body))).collect();
            running
                .into_iter()
                .filter_map(|run| run.join().ok())
                .collect()
        });
        assert_eq!(ids.len(), 8);
        assert!(ids.iter().all(|id| *id == id_for(body)), "{ids:?}");
        let others: BTreeSet<u32> = (0..100).map(|n| id_for(&format!("<b>{n}</b>"))).collect();
        assert_eq!(others.len(), 100);
        assert!(!others.contains(&id_for(body)));
    }

    fn png_of(width: u32, height: u32) -> String {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        bytes.extend(b"IHDR");
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes.extend([8, 6, 0, 0, 0, 0]);
        yi_types::encoding::base64(&bytes)
    }

    /// Dies with a picture stretched over its whole block: a short chart must keep its own
    /// cells, and a tall one shrinks to the rows with its width in proportion.
    #[test]
    fn a_picture_takes_its_own_cells_within_its_block() {
        let cell = (10, 20);
        assert_eq!(natural(&png_of(400, 100), 80, cell), (40, 5));
        assert_eq!(natural(&png_of(400, 480), 80, cell), (20, 12));
        assert_eq!(natural(&png_of(4000, 100), 80, cell), (80, 5));
        assert_eq!(natural(&png_of(400, 100), 0, cell), (1, 5));
    }
}
