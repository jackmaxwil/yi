//! A reply's `html` and `svg` fences as pictures in the solo transcript: their rows commit as
//! kitty placeholders, which a picture Moli draws fills wherever they have scrolled to.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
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
/// Bodies Moli could not draw, which render as their code from then on.
static FAILED: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

type Drawn = (u32, u16, (usize, usize), u64, Option<String>);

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
            let undrawn = (job.id, job.cols, job.cell, key(&job.body), None);
            let drawing = std::thread::Builder::new().spawn(move || {
                let png = yi_runtime::visual_snapshot(job.mime, &job.body, job.css, job.scale);
                let _ = sent.send((job.id, job.cols, job.cell, key(&job.body), png));
            });
            if drawing.is_err() {
                let _ = self.sent.send(undrawn);
            }
        }
    }
}

/// A body read the same from the parser's text and from its source lines, whatever container
/// indent or quote marks the source wears.
fn key(body: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    let lines = body
        .lines()
        .map(|line| crate::markdown::unquote(line).trim_end());
    lines
        .filter(|line| !line.is_empty())
        .for_each(|line| line.hash(&mut hasher));
    hasher.finish()
}

/// Whether Moli already failed to draw `body` in this process.
#[must_use]
pub fn failed(body: &str) -> bool {
    (FAILED.lock().unwrap_or_else(PoisonError::into_inner)).contains(&key(body))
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
    let mut hasher = DefaultHasher::new();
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
    /// already hold its placeholders; a picture already asked for is not asked for again.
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
            let drawable = yi_runtime::fence_fits(&body) && !failed(&body);
            if !drawable || !self.visuals.requested.insert(id) {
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
    }

    /// Invariant: a picture's rows name the image its whole body is drawn as, so with pictures on
    /// nothing commits from an html or svg fence's opener until the fence closes.
    pub(crate) fn held(&mut self, shown: usize) -> usize {
        if !self.theme.visuals {
            return shown;
        }
        let source = self.live_markdown.get(..shown).unwrap_or_default();
        if let Some((at, read)) = self.live_held.filter(|(at, _)| *at >= self.live_cut) {
            self.live_held = crate::markdown::holds(source, at, read).map(|read| (at, read));
            if self.live_held.is_some() {
                return at;
            }
        }
        let mut at = self.live_cut;
        for line in source.get(at..).unwrap_or_default().split_inclusive('\n') {
            let opener = line.trim_start();
            let info = opener.trim_start_matches(['`', '~']);
            let fence = opener.len().saturating_sub(info.len()) >= 3;
            if fence
                && crate::markdown::visual(info.trim()).is_some()
                && let Some(read) = crate::markdown::holds(source, at, (0, 0))
            {
                self.live_held = Some((at, read));
                return at;
            }
            at = at.saturating_add(line.len());
        }
        self.live_held = None;
        shown
    }
}

/// Sends each picture Moli finished as a virtual placement its placeholder rows display; one
/// it could not draw repaints history, where its fence now shows its code.
pub fn tick(app: &mut crate::app::App, out: &mut impl Write) {
    while let Ok((id, cols, cell, body, png)) = app.visuals.drawn.try_recv() {
        app.visuals.running = app.visuals.running.saturating_sub(1);
        match png {
            Some(png) => {
                let _ = show(out, id, natural(&png, cols, cell), &png);
            }
            None => {
                (FAILED.lock().unwrap_or_else(PoisonError::into_inner)).insert(body);
                app.pending_repaint = true;
                app.scheduler.request();
            }
        }
    }
    app.visuals.start();
}

/// The picture's own size in cells, at most the `cols` x [`ROWS`] its placeholders hold, so it
/// is drawn at its pixels from the top left rather than stretched over the whole block.
pub(crate) fn natural(png: &str, cols: u16, cell: (usize, usize)) -> (u16, u16) {
    let head = yi_types::image::strict_base64_head(png).unwrap_or_default();
    natural_side(yi_types::image::image_side("image/png", &head), cols, cell)
}

pub(crate) fn natural_side(
    side: Option<(u32, u32)>,
    cols: u16,
    (cell_w, cell_h): (usize, usize),
) -> (u16, u16) {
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

    /// Dies with blank rows under a fence Moli could not draw: the failure reaches `tick` inside a
    /// drawn frame, and the repaint that turns the fence into its code must outlive that frame.
    #[test]
    fn a_fence_moli_could_not_draw_shows_its_code() -> Result<(), String> {
        let mut theme = crate::colors::Theme::new(crate::colors::ColorTier::TrueColor, true);
        theme.visuals = true;
        let reply = "- chart:\n\n  ```svg\n  <svg id=never-drew/>\n  ```\n";
        let code = |theme: &crate::colors::Theme| {
            (crate::markdown::render_answer(reply, 80, theme).iter())
                .filter(|line| line.spans.iter().any(|s| s.content.contains("never-drew")))
                .count()
        };
        assert_eq!(code(&theme), 0, "a drawable fence showed its code");
        let blocks = crate::markdown::chip_blocks(reply);
        let Some(crate::markdown::Block::Visual(_, body)) = blocks.first() else {
            return Err(format!("no visual fence in {blocks:?}"));
        };
        let options = crate::app::TuiOptions {
            model: yi_runtime::faux::faux_model(),
            session_name: "s".to_owned(),
            cwd: "/tmp".to_owned(),
            lane: None,
            context_window: 128_000,
            session_dir: String::new(),
            keys: Vec::new(),
            initial_prompt: None,
            pace: 0,
            follow: yi_types::config::FollowMode::default(),
            subagent_linger: std::time::Duration::from_secs(20),
            assist: None,
            start_notice: None,
        };
        let mut app = crate::app::App::new(options, theme, crate::keymap::default_keymap(), 80);
        let failure = (id_for(body), 10, (8, 16), key(body), None);
        app.visuals
            .sent
            .send(failure)
            .map_err(|error| error.to_string())?;
        let tier = crate::colors::ColorTier::TrueColor;
        let backend = crate::capture::RecordingBackend::new(80, 24, None, tier)
            .map_err(|error| error.to_string())?;
        let mut terminal =
            crate::terminal::Terminal::new(backend, 3).map_err(|error| error.to_string())?;
        let mut images = crate::orb::Images::default();
        crate::render::step_frame(&mut app, &mut terminal, None, &mut images);
        assert!(
            app.scheduler.take_request(),
            "the failed picture's repaint was lost with its frame"
        );
        assert_eq!(code(&theme), 1, "a failed picture left its code hidden");
        Ok(())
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
