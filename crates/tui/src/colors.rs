use ratatui::style::{Color, Modifier, Style};

include!("../theme_keys.rs");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorTier {
    TrueColor,
    Ansi256,
    Ansi16,
}

pub fn detect_tier(colorterm: Option<&str>, term: Option<&str>) -> ColorTier {
    if colorterm.is_some_and(|v| v.contains("truecolor") || v.contains("24bit")) {
        return ColorTier::TrueColor;
    }
    match term {
        Some(t) if t.contains("256color") => ColorTier::Ansi256,
        Some(t) if t.contains("truecolor") => ColorTier::TrueColor,
        _ => ColorTier::Ansi16,
    }
}

/// `COLORFGBG` is `"<fg>;<bg>"`; bg 0-6 or 8 means a dark background.
/// Absent or unparseable defaults to dark (design §17.3).
pub fn detect_dark(colorfgbg: Option<&str>) -> bool {
    let Some(value) = colorfgbg else { return true };
    let Some(bg) = value.rsplit(';').next() else {
        return true;
    };
    match bg.trim().parse::<u8>() {
        Ok(n) => n < 7 || n == 8,
        Err(_) => true,
    }
}

#[derive(Debug, Clone, Copy, Hash)]
pub struct Theme {
    pub tier: ColorTier,
    pub dark: bool,
    pub accent: Color,
    pub text: Color,
    pub muted: Color,
    pub dim: Color,
    pub error: Color,
    pub warning: Color,
    pub success: Color,
    pub magenta: Color,
    pub cyan: Color,
    pub teal: Color,
    pub orange: Color,
    pub purple: Color,
    pub blue5: Color,
    /// The ground lifted toward white. Yi cannot probe the terminal background,
    /// so the tint is offered only where the theme already assumes its ground.
    pub user_bg: Option<Color>,
    /// Set by a surface that can press a run chip, so only it draws one.
    pub run: bool,
    /// Set where html and svg fences draw as pictures (the solo TUI on kitty with Moli).
    pub visuals: bool,
    /// Set where tool-result pictures draw as kitty placeholders (the console on kitty).
    pub pictures: bool,
    /// The screen's height, which the [`crate::budget`] sizes thought windows and cards from.
    pub rows: usize,
    /// `theme.callColor`: the code a tool call ran is coloured; off, one tone.
    pub call_color: bool,
    /// `theme.resultColor`: a tool call's result is coloured; off, one grey tone.
    pub result_color: bool,
    /// The colors a theme file set, by [`Over`] slot; an empty slot keeps the built-in role.
    pub file: [Option<Color>; OVERS],
}

impl Theme {
    pub fn new(tier: ColorTier, dark: bool) -> Self {
        let pick = |named, indexed| match tier {
            ColorTier::Ansi16 => named,
            _ => Color::Indexed(indexed),
        };
        let (muted, dim) = match tier {
            ColorTier::TrueColor => (Color::Rgb(120, 120, 120), Color::Rgb(160, 160, 160)),
            _ => (Color::DarkGray, Color::DarkGray),
        };
        let base = Self {
            tier,
            dark,
            accent: Color::Cyan,
            text: Color::Reset,
            muted,
            dim,
            error: Color::Red,
            warning: Color::Yellow,
            success: Color::Green,
            magenta: pick(Color::Magenta, 176),
            cyan: pick(Color::Cyan, 117),
            teal: pick(Color::Cyan, 79),
            orange: pick(Color::Yellow, 209),
            purple: pick(Color::Magenta, 219),
            blue5: pick(Color::LightBlue, 123),
            user_bg: None,
            run: false,
            visuals: false,
            pictures: false,
            rows: 24,
            call_color: true,
            result_color: true,
            file: [None; OVERS],
        };
        if tier != ColorTier::TrueColor || !dark {
            return base;
        }
        // Truecolor dark is the primary look: TokyoNight Moon values, chosen to sit on
        // translucent grounds without banding. Text stays Color::Reset so the terminal wins.
        Self {
            accent: Color::Rgb(0x82, 0xaa, 0xff),
            muted: Color::Rgb(0x82, 0x8b, 0xb8),
            dim: Color::Rgb(0x63, 0x6d, 0xa6),
            error: Color::Rgb(0xff, 0x75, 0x7f),
            warning: Color::Rgb(0xff, 0xc7, 0x77),
            success: Color::Rgb(0xc3, 0xe8, 0x8d),
            magenta: Color::Rgb(0xc0, 0x99, 0xff),
            cyan: Color::Rgb(0x86, 0xe1, 0xfc),
            teal: Color::Rgb(0x4f, 0xd6, 0xbe),
            orange: Color::Rgb(0xff, 0x96, 0x6c),
            purple: Color::Rgb(0xfc, 0xa7, 0xea),
            blue5: Color::Rgb(0x89, 0xdd, 0xff),
            user_bg: Some(Color::Rgb(0x2f, 0x33, 0x47)),
            ..base
        }
    }

    pub fn preserve_card_colours(&mut self, other: &Self) {
        (self.call_color, self.result_color) = (other.call_color, other.result_color);
    }

    pub fn dim_style(&self) -> Style {
        match self.tier {
            ColorTier::Ansi16 => Style::default().add_modifier(Modifier::DIM),
            _ => Style::default().fg(self.dim),
        }
    }

    /// Blank spacer rows included, so the band reads as one object.
    pub fn user_style(&self) -> Style {
        let style = match self.user_bg {
            Some(bg) => Style::default().bg(bg),
            None => Style::default(),
        };
        self.from_file(Over::UserText)
            .map_or(style, |color| style.fg(color))
    }

    pub fn from_file(&self, slot: Over) -> Option<Color> {
        self.file.get(slot as usize).copied().flatten()
    }

    pub fn file_or(&self, slot: Over, style: Style) -> Style {
        self.from_file(slot)
            .map_or(style, |color| Style::default().fg(color))
    }

    pub fn pick(&self, slot: Over, fallback: Color) -> Color {
        self.from_file(slot).unwrap_or(fallback)
    }

    /// A file's color in `slot`; the base roles are fields every painter already reads.
    pub(crate) fn set(&mut self, slot: Over, color: Color) {
        if let Some(cell) = self.file.get_mut(slot as usize) {
            *cell = Some(color);
        }
        self.accent = self.pick(Over::Accent, self.accent);
        self.text = self.pick(Over::Text, self.text);
        self.muted = self.pick(Over::Muted, self.muted);
        self.dim = self.pick(Over::Dim, self.dim);
        self.error = self.pick(Over::Error, self.error);
        self.warning = self.pick(Over::Warning, self.warning);
        self.success = self.pick(Over::Success, self.success);
        self.user_bg = self.from_file(Over::UserBg).or(self.user_bg);
    }

    /// What a cached row was painted with: it stays fresh only while this does.
    pub fn palette(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        let colors = Self {
            run: false,
            visuals: false,
            rows: 0,
            ..*self
        };
        colors.hash(&mut hasher);
        hasher.finish()
    }

    /// Invariant: the quiet tone is 7.2:1 on TokyoNight Moon's ground, measured, for the chrome
    /// that sits beside prose.
    pub fn quiet_style(&self) -> Style {
        let ours = self.tier == ColorTier::TrueColor && self.dark;
        if ours && self.from_file(Over::Muted).is_none() {
            Style::default().fg(Color::Rgb(0xa9, 0xb1, 0xd6))
        } else {
            self.muted_style()
        }
    }

    /// Invariant: a grey result is the muted tone, 4.6:1 on the moon ground where prose is 10.3:1.
    pub fn tool_text(&self) -> Style {
        if self.result_color {
            Style::default().fg(self.text)
        } else {
            self.muted_style()
        }
    }

    pub fn accent_style(&self) -> Style {
        Style::default().fg(self.accent)
    }

    /// The dark theme lifts its own ground; every other tier borrows the
    /// terminal's grey rather than inventing a palette.
    pub fn selection_bg(&self) -> Color {
        self.from_file(Over::Selected)
            .or(self.user_bg)
            .unwrap_or(Color::DarkGray)
    }

    /// The row of the session in front, a shade off the ground; the cursor row is louder.
    pub fn active_row_bg(&self) -> Color {
        if let Some(color) = self.from_file(Over::Selected) {
            return color;
        }
        match self.tier {
            ColorTier::Ansi16 => Color::DarkGray,
            _ if self.dark => Color::Rgb(0x1e, 0x1e, 0x2e),
            _ => Color::Indexed(254),
        }
    }

    pub fn muted_style(&self) -> Style {
        match self.tier {
            ColorTier::Ansi16 => Style::default().add_modifier(Modifier::DIM),
            _ => Style::default().fg(self.muted),
        }
    }
}

/// The four layers a diff row paints: the line-number gutter, the sign column,
/// the content, and the tint carried across the rest of the row.
#[derive(Debug, Clone, Copy)]
pub struct DiffRowStyle {
    pub gutter: Style,
    pub sign: Style,
    pub content: Style,
    pub fill: Option<Color>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffRowKind {
    Context,
    Added,
    Removed,
}

impl Theme {
    /// Fixed values: light needs a more saturated gutter to hold a
    /// number on the pastel, and at 16 colours the terminal owns the ground.
    pub fn diff_row(&self, kind: DiffRowKind) -> DiffRowStyle {
        let added = kind == DiffRowKind::Added;
        if kind == DiffRowKind::Context {
            return DiffRowStyle {
                gutter: self.dim_style(),
                sign: Style::default(),
                content: Style::default().fg(self.text),
                fill: None,
            };
        }
        let (slot, own) = if added {
            (Over::DiffAdded, self.success)
        } else {
            (Over::DiffRemoved, self.error)
        };
        let polarity = self.pick(slot, own);
        let Some((bg, gutter_bg)) = self.diff_fill(added) else {
            return DiffRowStyle {
                gutter: Style::default().add_modifier(Modifier::DIM),
                sign: Style::default().fg(polarity),
                content: Style::default().fg(polarity),
                fill: None,
            };
        };
        // Incident: a theme naming one var for success and its diff colour drew +/- rows in the
        // fill's own colour, a blank band; a pair under 3:1 takes the built-in polarity instead.
        let built = Self::new(self.tier, self.dark);
        let polarity = if contrast(polarity, bg).is_none_or(|ratio| ratio >= 3.0) {
            polarity
        } else if added {
            built.success
        } else {
            built.error
        };
        if self.dark {
            return DiffRowStyle {
                gutter: self.dim_style().bg(bg),
                sign: Style::default().fg(polarity).bg(bg),
                content: Style::default().fg(polarity).bg(bg),
                fill: Some(bg),
            };
        }
        let ink = match self.tier {
            ColorTier::TrueColor => Color::Rgb(0x1f, 0x23, 0x28),
            ColorTier::Ansi256 | ColorTier::Ansi16 => Color::Indexed(236),
        };
        DiffRowStyle {
            gutter: Style::default().fg(ink).bg(gutter_bg),
            sign: Style::default().fg(polarity).bg(bg),
            content: Style::default().bg(bg),
            fill: Some(bg),
        }
    }

    /// The built-in tint of a changed row and of its gutter, by tier and ground.
    fn diff_fill(&self, added: bool) -> Option<(Color, Color)> {
        let rgb = |r, g, b| Color::Rgb(r, g, b);
        Some(match (self.tier, self.dark, added) {
            (ColorTier::Ansi16, ..) => return None,
            (ColorTier::TrueColor, true, true) => (rgb(0x21, 0x3A, 0x2B), rgb(0x21, 0x3A, 0x2B)),
            (ColorTier::TrueColor, true, false) => (rgb(0x4A, 0x22, 0x1D), rgb(0x4A, 0x22, 0x1D)),
            (ColorTier::TrueColor, false, true) => (rgb(0xda, 0xfb, 0xe1), rgb(0xac, 0xee, 0xbb)),
            (ColorTier::TrueColor, false, false) => (rgb(0xff, 0xeb, 0xe9), rgb(0xff, 0xce, 0xcb)),
            (ColorTier::Ansi256, true, true) => (Color::Indexed(22), Color::Indexed(22)),
            (ColorTier::Ansi256, true, false) => (Color::Indexed(52), Color::Indexed(52)),
            (ColorTier::Ansi256, false, true) => (Color::Indexed(194), Color::Indexed(157)),
            (ColorTier::Ansi256, false, false) => (Color::Indexed(224), Color::Indexed(217)),
        })
    }
}

/// The colour a terminal shows for `color`; the 16 named colours and `Reset` are its own choice.
pub(crate) fn rgb_of(color: Color) -> Option<(u8, u8, u8)> {
    let level = |at: u8| [0, 95, 135, 175, 215, 255].get(usize::from(at)).copied();
    match color {
        Color::Rgb(r, g, b) => Some((r, g, b)),
        Color::Indexed(at @ 16..=231) => {
            let at = at - 16;
            Some((level(at / 36)?, level(at / 6 % 6)?, level(at % 6)?))
        }
        Color::Indexed(at @ 232..=255) => {
            let grey = (at - 232).saturating_mul(10).saturating_add(8);
            Some((grey, grey, grey))
        }
        _ => None,
    }
}

pub fn srgb_linear(c: u8) -> f64 {
    let c = f64::from(c) / 255.0;
    if c <= 0.039_28 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG's contrast ratio between two colours, when the terminal does not choose either.
pub fn contrast(one: Color, two: Color) -> Option<f64> {
    let luminance = |(r, g, b): (u8, u8, u8)| {
        0.2126 * srgb_linear(r) + 0.7152 * srgb_linear(g) + 0.0722 * srgb_linear(b)
    };
    let (one, two) = (luminance(rgb_of(one)?), luminance(rgb_of(two)?));
    Some((one.max(two) + 0.05) / (one.min(two) + 0.05))
}

pub const ACCENT_RGB: [(u8, u8, u8); 14] = [
    (0x82, 0xaa, 0xff),
    (0xc0, 0x99, 0xff),
    (0x4f, 0xd6, 0xbe),
    (0xff, 0xc7, 0x77),
    (0xc3, 0xe8, 0x8d),
    (0xff, 0x96, 0x6c),
    (0xfc, 0xa7, 0xea),
    (0x86, 0xe1, 0xfc),
    (0xb4, 0xbd, 0xff),
    (0xe0, 0xaf, 0x68),
    (0x9e, 0xce, 0x6a),
    (0xff, 0x75, 0x7f),
    (0x73, 0xda, 0xca),
    (0xff, 0xd7, 0xa3),
];

pub fn accent(index: usize) -> Color {
    let (r, g, b) = accent_rgb(index);
    Color::Rgb(r, g, b)
}

pub fn accent_rgb(index: usize) -> (u8, u8, u8) {
    ACCENT_RGB
        .get(index % ACCENT_RGB.len())
        .copied()
        .unwrap_or((0x4f, 0xd6, 0xbe))
}

pub fn accent_index(name: &str) -> usize {
    let mut hash = 0_u32;
    for byte in name.bytes() {
        hash = hash.wrapping_mul(31).wrapping_add(u32::from(byte));
    }
    (hash as usize) % ACCENT_RGB.len()
}

/// Stable, so a session or subagent keeps one accent across renders.
pub fn name_accent(name: &str) -> Color {
    accent(accent_index(name))
}

/// A plan child is named `<plan>/<todo>`: its own name is the part after the last slash.
pub fn leaf_name(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

/// Two-letter tile: the first two alphanumerics, uppercased; `··` for nothing to say.
pub fn name_tile(name: &str) -> String {
    let letters: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    match letters.chars().count() {
        0 => "··".to_owned(),
        1 => format!("{letters}·"),
        _ => letters,
    }
}

pub fn tile_style_at(index: usize) -> Style {
    Style::default()
        .fg(Color::Rgb(0x1a, 0x1b, 0x26))
        .bg(accent(index))
        .add_modifier(Modifier::BOLD)
}
