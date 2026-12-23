use std::time::{Duration, Instant};

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use crate::colors::{ColorTier, Theme};

/// Invariant: one elapsed for every animated glyph, so the screen pulses in
/// step. Braille at `TICK_MS` is a call in flight; this is agent work.
pub const PULSE_PERIOD_MS: u128 = 250;
pub const PULSE_FRAMES: [char; 4] = ['◇', '◈', '◆', '◈'];

/// The frame scheduler's resolution: a shorter dwell renders as one tick.
pub const TICK_MS: u128 = 80;

pub fn elapsed_of(phase: usize) -> u128 {
    u128::try_from(phase).unwrap_or(0).saturating_mul(TICK_MS)
}

pub(crate) fn elapsed_ms(since: Instant, now: Instant) -> u64 {
    u64::try_from(now.saturating_duration_since(since).as_millis()).unwrap_or(0)
}

/// What every on-screen duration and animation reads. A drive script that steps time freezes it,
/// so a spinner, a reveal or an elapsed label lands on the same frame on every run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Clock {
    #[default]
    Real,
    Fixed(Instant),
}

impl Clock {
    pub fn now(self) -> Instant {
        match self {
            Self::Real => Instant::now(),
            Self::Fixed(at) => at,
        }
    }

    pub fn since(self, at: Instant) -> Duration {
        self.now().saturating_duration_since(at)
    }

    /// A step that would overflow `Instant` holds still rather than panic.
    pub fn advance(&mut self, by: Duration) {
        if let Self::Fixed(at) = self {
            *at = at.checked_add(by).unwrap_or(*at);
        }
    }
}

/// A band swept across the text, phase taken from the process clock so two
/// shimmering rows are never out of step.
const SWEEP_MS: u128 = 2_000;
const BAND: f64 = 5.0;
const PAD: f64 = 10.0;
const FULL: u16 = 255;

/// The frame showing after `elapsed_ms`, one step per pulse period.
fn frame_at<T: Copy>(frames: &[T], elapsed_ms: u128) -> Option<T> {
    let step = usize::try_from(elapsed_ms / PULSE_PERIOD_MS).unwrap_or(0);
    frames.get(step.checked_rem(frames.len())?).copied()
}

pub fn pulse_frame(elapsed_ms: u128) -> char {
    frame_at(&PULSE_FRAMES, elapsed_ms).unwrap_or('◆')
}

pub const TAB_MARK_FRAMES: [&str; 4] = ["○", "◎", "◉", "◎"];

/// Invariant: OSC 2 stays text-only; its four-frame pulse stays distinct from the kitty orb.
pub fn tab_title_pulse(elapsed: Duration) -> &'static str {
    frame_at(&TAB_MARK_FRAMES, elapsed.as_millis()).unwrap_or("◎")
}

/// What a terminal tab says about the foreground run; the one table the solo TUI and the
/// console both read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TabMark {
    Working,
    Attention,
    Ready,
}

/// `Yi > label` ready, `Yi ! label` waiting on you, `Yi ○ label` working; no label keeps the mark.
pub fn tab_title(label: &str, mark: TabMark, elapsed: Duration) -> String {
    let glyph = match mark {
        TabMark::Working => tab_title_pulse(elapsed),
        TabMark::Attention => "!",
        TabMark::Ready => ">",
    };
    if label.is_empty() {
        format!("Yi {glyph}")
    } else {
        format!("Yi {glyph} {label}")
    }
}

/// The band's weight at `column` as an alpha in `0..=FULL`, 0 outside it — the
/// one place a cosine becomes an integer.
fn weight(column: f64, head: f64) -> u16 {
    let distance = (column - head).abs();
    if distance > BAND {
        return 0;
    }
    let raw = 0.5 * (1.0 + (std::f64::consts::PI * distance / BAND).cos());
    (raw * f64::from(FULL)).round().clamp(0.0, f64::from(FULL)) as u16
}

pub(crate) fn blend(from: Color, to: Color, alpha: u16) -> Color {
    let alpha = alpha.min(FULL);
    let mix = |a: u8, b: u8| {
        let far = u16::from(a).saturating_mul(FULL.saturating_sub(alpha));
        let near = u16::from(b).saturating_mul(alpha);
        u8::try_from(far.saturating_add(near) / FULL).unwrap_or(u8::MAX)
    };
    match (from, to) {
        (Color::Rgb(ar, ag, ab), Color::Rgb(br, bg, bb)) => {
            Color::Rgb(mix(ar, br), mix(ag, bg), mix(ab, bb))
        }
        _ => to,
    }
}

fn as_f64(value: u128) -> f64 {
    f64::from(u32::try_from(value).unwrap_or(u32::MAX))
}

/// Text with a band sweeping across it, interpolating toward the theme's own text colour so
/// it reads on any ground; below truecolor the same weight quantises into three attributes.
pub fn shimmer(text: &str, elapsed_ms: u128, theme: &Theme) -> Vec<Span<'static>> {
    let count = text.chars().count();
    if count == 0 {
        return Vec::new();
    }
    let period = as_f64(u128::try_from(count).unwrap_or(0)) + 2.0 * PAD;
    let head = as_f64(elapsed_ms % SWEEP_MS) / as_f64(SWEEP_MS) * period - PAD;
    let base = theme.dim_style();
    let mut out: Vec<Span<'static>> = Vec::new();
    for (index, ch) in text.chars().enumerate() {
        let alpha = weight(as_f64(u128::try_from(index).unwrap_or(0)), head);
        let style = match theme.tier {
            ColorTier::TrueColor if alpha == 0 => base,
            ColorTier::TrueColor => Style::default()
                .fg(blend(theme.dim, theme.text, alpha.saturating_mul(9) / 10))
                .add_modifier(Modifier::BOLD),
            _ if alpha < FULL / 5 => base,
            _ if alpha < FULL * 3 / 5 => Style::default().fg(theme.muted),
            _ => Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
        };
        // Runs of one style coalesce, so a row emits a handful of spans rather
        // than one per character.
        match out.last_mut() {
            Some(span) if span.style == style => span.content.to_mut().push(ch),
            _ => out.push(Span::styled(ch.to_string(), style)),
        }
    }
    out
}

/// Rows that land at once roll in one a frame, as the owner chose, faster only when far behind:
/// past this many rows behind the step grows, so 200 rows land in under 70 frames, not 200.
const ROLL_ROWS: usize = 24;
/// Rows a follower lets through this frame: half the window for a page, never past the cap.
pub(crate) fn follow_step(
    mode: yi_types::config::FollowMode,
    behind: usize,
    height: usize,
    cap: usize,
) -> usize {
    match mode {
        yi_types::config::FollowMode::Slide => behind.div_ceil(ROLL_ROWS),
        yi_types::config::FollowMode::Page => (height / 2).max(1).min(cap).min(behind),
        yi_types::config::FollowMode::Still => behind,
    }
}

#[cfg(test)]
mod tests {
    use super::{TabMark, tab_title, tab_title_pulse};
    use std::time::Duration;

    #[test]
    fn tab_title_pulse_changes_at_250ms_boundaries() {
        for (millis, frame) in [
            (0, "○"),
            (249, "○"),
            (250, "◎"),
            (499, "◎"),
            (500, "◉"),
            (750, "◎"),
            (1_000, "○"),
        ] {
            assert_eq!(tab_title_pulse(Duration::from_millis(millis)), frame);
        }
    }

    #[test]
    fn every_working_frame_is_one_cell_wide() {
        for frame in super::TAB_MARK_FRAMES {
            assert_eq!(
                unicode_width::UnicodeWidthStr::width(frame),
                1,
                "a wide frame shifts the label: {frame:?}"
            );
        }
    }

    #[test]
    fn tab_title_keeps_the_marker_when_the_label_is_empty() {
        let at = |label, mark, ms| tab_title(label, mark, Duration::from_millis(ms));
        assert_eq!(at("", TabMark::Ready, 0), "Yi >");
        assert_eq!(at("Fix the gauge", TabMark::Ready, 0), "Yi > Fix the gauge");
        assert_eq!(
            at("Fix the gauge", TabMark::Attention, 0),
            "Yi ! Fix the gauge"
        );
        assert_eq!(
            at("Fix the gauge", TabMark::Working, 250),
            "Yi ◎ Fix the gauge"
        );
    }
}
