//! Tool-result pictures drawn natively: PNG bytes go to the terminal as kitty placeholders, so a
//! transparent pixel shows the terminal's own ground instead of a page painted behind it.

use std::collections::{BTreeSet, VecDeque};
use std::io::Write;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};

/// Base64 characters past which a picture is not sent, matching the linked-page cap.
pub const MAX_CHARS: usize = 8 * 1024 * 1024;
/// Pictures decoded at once; a session replay queues the rest.
const RUNNING: usize = 2;

/// Images whose decode failed or whose bytes are not a PNG, which draw as their rails from then on.
static FAILED: Mutex<BTreeSet<u32>> = Mutex::new(BTreeSet::new());

struct Job {
    id: u32,
    data: String,
    cols: u16,
    cell: (usize, usize),
}

type Drawn = (u32, Option<Vec<u8>>);

#[derive(Debug, Clone)]
pub struct Picture {
    pub mime: String,
    pub data: String,
    pub id: u32,
    pub drawable: bool,
    pub side: Option<(u32, u32)>,
}

impl Picture {
    #[must_use]
    pub fn new(mime: &str, data: &str) -> Self {
        let head = yi_types::image::strict_base64_head(data);
        Self {
            id: crate::visual::id_for(data),
            drawable: drawable(mime, data),
            side: head.and_then(|head| yi_types::image::image_side(mime, &head)),
            mime: mime.to_owned(),
            data: data.to_owned(),
        }
    }
}

pub struct Pictures {
    running: usize,
    queue: VecDeque<Job>,
    requested: BTreeSet<(u32, u16, u16)>,
    sent: Sender<Drawn>,
    drawn: Receiver<Drawn>,
}

impl Default for Pictures {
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

impl Pictures {
    fn start(&mut self) {
        while self.running < RUNNING {
            let Some(job) = self.queue.pop_front() else {
                return;
            };
            self.running = self.running.saturating_add(1);
            let (sent, id) = (self.sent.clone(), job.id);
            let drawing = std::thread::Builder::new().spawn(move || {
                let bytes = draw(&job);
                let _ = sent.send((job.id, bytes));
            });
            if drawing.is_err() {
                let _ = self.sent.send((id, None));
            }
        }
    }
}

/// Whether `mime` and `data` are a PNG this path can send: strict base64, PNG magic, under the cap.
#[must_use]
pub fn drawable(mime: &str, data: &str) -> bool {
    mime == "image/png"
        && data.len() <= MAX_CHARS
        && yi_types::image::base64_has_magic("image/png", data)
}

/// Whether this picture's bytes could not be drawn, so its rows fall back to the rails.
#[must_use]
pub fn failed(id: u32) -> bool {
    (FAILED.lock().unwrap_or_else(PoisonError::into_inner)).contains(&id)
}

/// The escape bytes for one picture: its own PNG when it fits its cells, otherwise a PNG decoded
/// and box-shrunk to them and sent as deflated RGBA. `None` when the PNG cannot be read.
fn draw(job: &Job) -> Option<Vec<u8>> {
    let (cols, rows) = crate::visual::natural(&job.data, job.cols, job.cell);
    let head = yi_types::image::strict_base64_head(&job.data)?;
    let (w, h) = yi_types::image::image_side("image/png", &head)?;
    let box_w = u64::from(cols).saturating_mul(u64::try_from(job.cell.0).unwrap_or(1));
    let box_h = u64::from(rows).saturating_mul(u64::try_from(job.cell.1).unwrap_or(1));
    let mut out = Vec::new();
    if u64::from(w) <= box_w && u64::from(h) <= box_h {
        crate::orb::kitty::transmit_base64(&mut out, job.id, &job.data, "f=100").ok()?;
    } else {
        let (rgba, size) = shrink_png(&job.data, box_w, box_h)?;
        crate::orb::kitty::transmit(&mut out, job.id, &rgba, size).ok()?;
    }
    write!(
        out,
        "\x1b_Ga=p,U=1,i={},c={cols},r={rows},q=2\x1b\\",
        job.id
    )
    .ok()?;
    Some(out)
}

/// A PNG decoded, box-shrunk to fit `box_w` x `box_h` pixels, as RGBA.
fn shrink_png(data: &str, box_w: u64, box_h: u64) -> Option<(Vec<u8>, (usize, usize))> {
    let bytes = yi_types::image::strict_base64(data)?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes.as_slice()));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (
        usize::try_from(info.width).ok()?,
        usize::try_from(info.height).ok()?,
    );
    if w == 0 || h == 0 {
        return None;
    }
    let rgba = to_rgba(buf.get(..info.buffer_size())?, info.color_type);
    if rgba.len() != w.saturating_mul(h).saturating_mul(4) {
        return None;
    }
    let (mut tw, mut th) = (u64::try_from(w).ok()?, u64::try_from(h).ok()?);
    if tw > box_w || th > box_h {
        if box_w.saturating_mul(th) <= box_h.saturating_mul(tw) {
            th = (th.saturating_mul(box_w) / tw).max(1);
            tw = box_w.max(1);
        } else {
            tw = (tw.saturating_mul(box_h) / th).max(1);
            th = box_h.max(1);
        }
    }
    let (tw, th) = (usize::try_from(tw).ok()?, usize::try_from(th).ok()?);
    Some((box_shrink(&rgba, w, h, tw, th), (tw, th)))
}

/// Any PNG color type as RGBA8; `EXPAND` has already turned palettes into RGB or RGBA.
fn to_rgba(buf: &[u8], color: png::ColorType) -> Vec<u8> {
    match color {
        png::ColorType::Rgba => buf.to_vec(),
        png::ColorType::Rgb => buf
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => buf
            .chunks_exact(2)
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        png::ColorType::Indexed => Vec::new(),
    }
}

/// Box-shrink RGBA to `tw` x `th`, weighting colour by alpha so a transparent neighbour does not
/// darken or lighten an edge pixel.
fn box_shrink(src: &[u8], w: usize, h: usize, tw: usize, th: usize) -> Vec<u8> {
    if tw == w && th == h {
        return src.to_vec();
    }
    let mut out = vec![0u8; tw.saturating_mul(th).saturating_mul(4)];
    for ty in 0..th {
        let y0 = ty.saturating_mul(h) / th;
        let y1 = ((ty.saturating_add(1)).saturating_mul(h) / th)
            .max(y0.saturating_add(1))
            .min(h);
        for tx in 0..tw {
            let x0 = tx.saturating_mul(w) / tw;
            let x1 = ((tx.saturating_add(1)).saturating_mul(w) / tw)
                .max(x0.saturating_add(1))
                .min(w);
            let mut acc = [0u64; 4];
            let mut n = 0u64;
            for y in y0..y1 {
                for x in x0..x1 {
                    let at = y.saturating_mul(w).saturating_add(x).saturating_mul(4);
                    let Some(p) = src.get(at..at.saturating_add(4)) else {
                        continue;
                    };
                    let alpha = u64::from(p[3]);
                    acc[0] = acc[0].saturating_add(u64::from(p[0]).saturating_mul(alpha));
                    acc[1] = acc[1].saturating_add(u64::from(p[1]).saturating_mul(alpha));
                    acc[2] = acc[2].saturating_add(u64::from(p[2]).saturating_mul(alpha));
                    acc[3] = acc[3].saturating_add(alpha);
                    n = n.saturating_add(1);
                }
            }
            let at = ty.saturating_mul(tw).saturating_add(tx).saturating_mul(4);
            let Some(o) = out.get_mut(at..at.saturating_add(4)) else {
                continue;
            };
            let alpha = acc[3];
            if alpha > 0 {
                o[0] = (acc[0] / alpha) as u8;
                o[1] = (acc[1] / alpha) as u8;
                o[2] = (acc[2] / alpha) as u8;
            }
            o[3] = (alpha / n.max(1)) as u8;
        }
    }
    out
}

/// Writes each picture that finished drawing as its kitty escapes; one the decoder refused
/// repaints history, where its rows fall back to the rails.
pub fn tick(app: &mut crate::app::App, out: &mut impl Write) {
    while let Ok((id, bytes)) = app.pictures.drawn.try_recv() {
        app.pictures.running = app.pictures.running.saturating_sub(1);
        match bytes {
            Some(bytes) if app.kitty => {
                let _ = out.write_all(&bytes);
            }
            Some(_) => {}
            None => {
                (FAILED.lock().unwrap_or_else(PoisonError::into_inner)).insert(id);
                app.pending_repaint = true;
                app.scheduler.request();
            }
        }
    }
    app.pictures.start();
}

impl crate::app::App {
    /// Queues each PNG picture of the committed tool cell it has not asked for yet.
    pub(crate) fn commit_pictures(&mut self, cell: &crate::cell::Cell) {
        let crate::cell::Cell::Tool(tool) = cell else {
            return;
        };
        if !self.theme.run {
            return;
        }
        let cols = crate::visual::cols(self.content_width());
        let cell_pixels = crate::chrome::cell_pixels().unwrap_or((8, 16));
        queue(&mut self.pictures, tool, cols, cell_pixels);
        self.pictures.start();
    }

    pub(crate) fn commit_history_pictures(&mut self, width: usize) {
        if !self.theme.run {
            return;
        }
        let cols = crate::visual::cols(width);
        let cell_pixels = crate::chrome::cell_pixels().unwrap_or((8, 16));
        for index in 0..self.history.len() {
            let Some(crate::cell::Cell::Tool(tool)) = self.history.cell(index) else {
                continue;
            };
            queue(&mut self.pictures, tool, cols, cell_pixels);
        }
        self.pictures.start();
    }
}

fn queue(pictures: &mut Pictures, tool: &crate::cell::ToolCell, cols: u16, cell: (usize, usize)) {
    for picture in &tool.pictures {
        if !picture.drawable || failed(picture.id) {
            continue;
        }
        let (cols, rows) = crate::visual::natural_side(picture.side, cols, cell);
        if !pictures.requested.insert((picture.id, cols, rows)) {
            continue;
        }
        pictures.queue.push_back(Job {
            id: picture.id,
            data: picture.data.clone(),
            cols,
            cell,
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn png_rgba(
        w: u32,
        h: u32,
        pixel: impl Fn(u32, u32) -> [u8; 4],
    ) -> Result<String, Box<dyn std::error::Error>> {
        let mut data = Vec::new();
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&pixel(x, y));
            }
        }
        {
            let mut encoder = png::Encoder::new(&mut data, w, h);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header()?;
            writer.write_image_data(&rgba)?;
        }
        Ok(yi_types::encoding::base64(&data))
    }

    /// Dies with the white slab: a transparent picture's escapes carry its own PNG (alpha intact)
    /// and the same id the placeholder rows carry, so the terminal composites it over its ground.
    #[test]
    fn a_transparent_png_goes_to_the_terminal_under_one_id()
    -> Result<(), Box<dyn std::error::Error>> {
        let data = png_rgba(8, 8, |_, _| [255, 0, 0, 0])?;
        assert!(drawable("image/png", &data));
        let id = crate::visual::id_for(&data);
        let job = Job {
            id,
            data: data.clone(),
            cols: 80,
            cell: (8, 16),
        };
        let bytes = draw(&job).ok_or("a drawable png did not draw")?;
        let said = String::from_utf8_lossy(&bytes);
        assert!(said.contains(&format!("f=100,a=t,i={id},")), "{said:.80}");
        assert!(
            said.ends_with(&format!("\x1b_Ga=p,U=1,i={id},c=1,r=1,q=2\x1b\\")),
            "{said:.80}"
        );
        Ok(())
    }

    /// Dies with the original 1.4 MB upload winning over a 12-row thumbnail: a PNG larger than
    /// its cell box is decoded, box-shrunk and sent as compact deflated RGBA.
    #[test]
    fn a_png_past_its_box_is_shrunk_to_rgba() -> Result<(), Box<dyn std::error::Error>> {
        let data = png_rgba(64, 96, |x, y| [x as u8, y as u8, 40, 255])?;
        let id = 8123;
        let job = Job {
            id,
            data: data.clone(),
            cols: 2,
            cell: (8, 16),
        };
        let bytes = draw(&job).ok_or("a drawable png did not draw")?;
        let said = String::from_utf8_lossy(&bytes);
        assert!(said.contains("f=32,o=z"), "{said:.80}");
        assert!(said.contains(&format!("a=t,i={id},")), "{said:.80}");
        assert!(
            said.contains(&format!("a=p,U=1,i={id},c=2,r=6,q=2")),
            "{said:.80}"
        );
        assert!(said.contains("s=16,v=24,"), "{said:.80}");
        assert!(!said.contains("f=100"), "the original png was sent whole");
        Ok(())
    }

    /// Dies with a corrupt PNG left as placeholder cells: the failed id falls back to rails.
    #[test]
    fn a_corrupt_png_does_not_draw() {
        let broken = yi_types::encoding::base64(b"\x89PNG\r\n\x1a\n not really");
        let job = Job {
            id: 8124,
            data: broken,
            cols: 80,
            cell: (8, 16),
        };
        assert!(draw(&job).is_none());
    }

    /// Dies with a cap the model cannot see: a picture over the base64 cap draws its notice.
    #[test]
    fn a_picture_past_the_cap_says_so() {
        let mut theme = crate::colors::Theme::new(crate::colors::ColorTier::TrueColor, true);
        theme.pictures = true;
        theme.run = true;
        let data = "A".repeat(MAX_CHARS + 4);
        let picture = Picture::new("image/png", &data);
        let rows = crate::markdown::picture_rows(&picture, 80, &theme);
        let text: String = rows
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
            .collect();
        assert!(text.contains("[…"), "{text:.160}");
        assert!(
            text.contains(&format!("{} chars, cap 8 MiB", MAX_CHARS + 4)),
            "{text:.160}"
        );
    }

    /// Dies with an opaque image over-transparent at its own alpha: the shrink keeps the alpha
    /// weight, so a fully transparent pixel stays transparent.
    #[test]
    fn the_shrink_keeps_transparency() {
        let src = vec![0, 0, 0, 0, 255, 0, 0, 255, 255, 0, 0, 255, 0, 0, 0, 0];
        let out = box_shrink(&src, 2, 2, 1, 1);
        assert_eq!(out, vec![255, 0, 0, 127]);
    }

    /// Dies with a kitty terminal left on blank rails: with pictures on, a PNG under the cap
    /// draws placeholder cells naming its image id, and without pictures keeps its rails.
    #[test]
    fn a_png_picture_takes_placeholder_rows() -> Result<(), Box<dyn std::error::Error>> {
        let data = png_rgba(16, 16, |_, _| [255, 0, 0, 0])?;
        let picture = Picture::new("image/png", &data);
        let mut theme = crate::colors::Theme::new(crate::colors::ColorTier::TrueColor, true);
        theme.run = true;
        theme.pictures = true;
        let rows = crate::markdown::picture_rows(&picture, 80, &theme);
        assert!(
            rows.len() >= 2,
            "header and placeholder rows: {}",
            rows.len()
        );
        let id = picture.id;
        let text: String = rows[1]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        assert!(text.contains('\u{10EEEE}'), "{text:?}");
        let ink = rows[1].spans.iter().find_map(|span| match span.style.fg {
            Some(ratatui::style::Color::Rgb(r, g, b)) if span.content.contains('\u{10EEEE}') => {
                Some((r, g, b))
            }
            _ => None,
        });
        assert_eq!(ink, Some(((id >> 16) as u8, (id >> 8) as u8, id as u8)));
        theme.pictures = false;
        let rails = crate::markdown::picture_rows(&picture, 80, &theme);
        assert_eq!(rails.len(), 1 + crate::markdown::VISUAL_ROWS);
        Ok(())
    }

    #[test]
    fn a_failed_png_says_so_and_falls_back_to_rails() -> Result<(), Box<dyn std::error::Error>> {
        let data = png_rgba(9, 7, |x, y| [x as u8, y as u8, 13, 255])?;
        let picture = Picture::new("image/png", &data);
        (FAILED.lock().unwrap_or_else(PoisonError::into_inner)).insert(picture.id);
        let mut theme = crate::colors::Theme::new(crate::colors::ColorTier::TrueColor, true);
        theme.run = true;
        theme.pictures = true;
        let rows = crate::markdown::picture_rows(&picture, 80, &theme);
        (FAILED.lock().unwrap_or_else(PoisonError::into_inner)).remove(&picture.id);
        let text: String = rows
            .iter()
            .flat_map(|line| line.spans.iter().map(|span| span.content.as_ref()))
            .collect();
        assert!(
            text.contains("[…] not drawn: the PNG could not be decoded"),
            "{text:.160}"
        );
        assert_eq!(rows.len(), 1 + crate::markdown::VISUAL_ROWS);
        Ok(())
    }
}
