//! A file's clashes settled one at a time in its editor panel: the asks, the keys, and what is
//! drawn in place of the text.

use std::ops::Range;
use std::time::Instant;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use yi_tui::colors::Theme;
use yi_tui::highlight;
use yi_types::settle::{SettleAsk, SettleResult, Side};
use yi_types::settle_screen::{
    Clashes, NOT_BY_LINE, Row, Screen, Tint, Whose, ago, flush, held_text, lines_of,
};

use crate::commit::UNSEEN;
use crate::model::{Drawn, Editor};

const OVER: &str = "y starts over and drops every answer for this file · any other key cancels";

const OLDER: &str = "this Yi server is older and cannot settle clashes one by one; restart it, or keep one text whole";

pub(crate) struct Settling {
    pub clashes: Clashes,
    /// The file's text is up and takes the keys: the person's own words for one clash.
    pub writing: bool,
    /// `0` was pressed: a `y` throws the answers away, once the question was drawn.
    pub armed: bool,
    seen: bool,
    pub top: usize,
    /// The clash on screen changed, so the next draw brings its texts into view.
    moved: bool,
    turn: u64,
    drawn: Drawn<(u64, u16, u64)>,
    /// The rows of `drawn` from the open clash's own in the list to the end of its texts.
    cards: Range<usize>,
}

impl Settling {
    fn drew(&mut self) {
        self.turn = self.turn.wrapping_add(1);
        self.moved = true;
    }

    /// `clash 2 of 2 · 1 settled`, beside the file's name.
    pub(crate) fn aside(&self) -> String {
        let Some(screen) = &self.clashes.screen else {
            return "reading the clashes…".to_owned();
        };
        let clashes = screen.clashes().len();
        if screen.left() == 0 || clashes < 2 {
            return screen.standing();
        }
        let at = screen.at().saturating_add(1);
        let settled = clashes.saturating_sub(screen.left());
        format!("clash {at} of {clashes} · {settled} settled")
    }
}

impl Editor {
    pub(crate) fn open_settling(&mut self) {
        self.past = None;
        self.draft.settling = Some(Settling {
            clashes: Clashes::new(),
            writing: false,
            armed: false,
            seen: false,
            top: 0,
            moved: true,
            turn: 0,
            drawn: None,
            cards: 0..0,
        });
    }

    pub(crate) fn next_settle(&mut self) -> Option<SettleAsk> {
        self.draft.settling.as_ref()?;
        let holds = self.host_holds();
        self.draft.settling.as_mut()?.clashes.next(holds)
    }

    /// Reads the host's answer; what comes back is said to the person.
    pub(crate) fn settle_answered(
        &mut self,
        result: Result<SettleResult, String>,
        at: Instant,
    ) -> Option<String> {
        let whose = match self.draft.by_yi {
            true => Whose::Yi,
            false => Whose::File,
        };
        let heard = self
            .draft
            .settling
            .as_mut()?
            .clashes
            .answered(result, whose);
        // The host's text may have moved with the answer.
        self.draft.look(at);
        match heard {
            Ok(said) => {
                self.draft.settling.as_mut()?.drew();
                said.map(str::to_owned)
            }
            Err(why) => {
                self.draft.settling = None;
                let older = why.contains("unknown method");
                Some(if older { OLDER.to_owned() } else { why })
            }
        }
    }

    /// A key while the clashes are up. What the person asked of Yi, or what is said, comes back.
    pub(crate) fn settling_key(&mut self, key: KeyEvent) -> Option<Asked> {
        let page = usize::from(self.room.height).saturating_sub(1).max(1);
        let settling = self.draft.settling.as_mut()?;
        let slide = match key.code {
            KeyCode::Up => -1,
            KeyCode::Down => 1,
            KeyCode::PageUp => 0_isize.saturating_sub_unsigned(page),
            KeyCode::PageDown => 0_isize.saturating_add_unsigned(page),
            _ => 0,
        };
        settling.top = settling.top.saturating_add_signed(slide);
        if key.code == KeyCode::Esc {
            self.draft.settling = None;
            return None;
        }
        let armed = std::mem::take(&mut settling.armed);
        let screen = settling.clashes.screen.as_mut()?;
        if !(key.modifiers - KeyModifiers::SHIFT).is_empty() {
            return None;
        }
        let by_line = matches!(key.code, KeyCode::Char('3' | '4' | 'e' | 'a'));
        if by_line && screen.whole().is_some() {
            return Some(Asked::Said(NOT_BY_LINE.to_owned()));
        }
        let side = match key.code {
            KeyCode::Char('1') => Side::Yours,
            KeyCode::Char('2') => Side::Theirs,
            KeyCode::Char('3') => Side::Both,
            KeyCode::Char('e') => Side::Own,
            KeyCode::Char('4') => {
                settling.clashes.neither();
                return None;
            }
            KeyCode::Char('n') => {
                screen.step(1);
                settling.drew();
                return None;
            }
            KeyCode::Char('N') => {
                screen.step(-1);
                settling.drew();
                return None;
            }
            KeyCode::Char('y') if armed && !settling.seen => {
                settling.armed = true;
                return Some(Asked::Said(UNSEEN.to_owned()));
            }
            KeyCode::Char('y') if armed => {
                settling.clashes.start_over();
                return None;
            }
            KeyCode::Char('0') => {
                (settling.armed, settling.seen) = (true, false);
                return None;
            }
            KeyCode::Char('a') => return screen.question().map(Asked::Yi),
            _ => return None,
        };
        let own = side == Side::Own;
        let line = screen.shown().map(|spot| spot.lines.start);
        if settling.clashes.pick(side) && own {
            settling.writing = true;
            self.jump(line.unwrap_or(0), 0);
        }
        None
    }

    /// Back from the person's own words to the clashes.
    pub(crate) fn wrote(&mut self) {
        if let Some(settling) = &mut self.draft.settling {
            settling.writing = false;
            settling.clashes.look();
        }
    }
}

/// What a key in the clashes leaves for the app to do.
pub(crate) enum Asked {
    /// Words for the chat, for the person to send.
    Yi(String),
    Said(String),
}

type Rows = (Vec<Line<'static>>, Option<(usize, usize)>);

/// The clashes, the open one's texts and the result; `None` while the file's own text is up.
pub(crate) fn view(editor: &mut Editor, inner: Rect, theme: &Theme) -> Option<Rows> {
    let lang = editor.lang.clone();
    let settling = editor.draft.settling.as_mut().filter(|s| !s.writing)?;
    let now = crate::model::now_ms();
    let key = (settling.turn, inner.width, now / 60_000);
    let mut drawn = settling.drawn.take();
    let (screen, width) = (settling.clashes.screen.as_ref(), usize::from(inner.width));
    let mut cards = settling.cards.clone();
    let all = crate::panes::cached(&mut drawn, key, theme.palette(), || {
        let Some(screen) = screen else {
            return vec![Line::styled("reading the clashes…", theme.muted_style())];
        };
        let sheet = Sheet {
            screen,
            lang: lang.as_deref(),
            width,
            now,
            theme,
        };
        let (rows, at) = sheet.rows();
        cards = at;
        rows
    });
    let height = usize::from(inner.height).max(1);
    if std::mem::take(&mut settling.moved) {
        // Both its texts are in view, from as near the top as they fit.
        settling.top = cards.end.saturating_sub(height).min(cards.start);
    }
    settling.cards = cards;
    settling.top = settling.top.min(all.len().saturating_sub(height));
    let rows = all.iter().skip(settling.top).take(height);
    let mut rows: Vec<Line<'static>> = rows.cloned().collect();
    if settling.armed {
        let room = (width, usize::from(inner.height));
        let (asked, whole) = crate::commit::question(OVER, room, theme);
        settling.seen |= whole;
        rows.resize(height.saturating_sub(asked.len()), Line::default());
        rows.extend(asked);
    }
    let extent = (all.len() > height).then_some((all.len(), settling.top));
    settling.drawn = drawn;
    Some((rows, extent))
}

struct Sheet<'a> {
    screen: &'a Screen,
    lang: Option<&'a str>,
    width: usize,
    now: u64,
    theme: &'a Theme,
}

impl Sheet<'_> {
    fn strong(&self) -> Style {
        Style::default()
            .fg(self.theme.text)
            .add_modifier(Modifier::BOLD)
    }

    fn code(&self, text: &str) -> Vec<Line<'static>> {
        let base = Style::default().fg(self.theme.text);
        let mut lang = self.lang.and_then(highlight::lang_for);
        let lines = text.lines().map(|line| {
            let line = yi_tui::markdown::expand_tabs_at(line, 0);
            Line::from(match &mut lang {
                Some(lang) => highlight::spans(&line, lang, self.theme, base),
                None => vec![Span::styled(line, base)],
            })
        });
        lines.collect()
    }

    /// Every row, and those of the clash on screen.
    fn rows(&self) -> (Vec<Line<'static>>, Range<usize>) {
        let mut rows = vec![Line::default()];
        for note in self.screen.notes() {
            let line = Line::styled(note, self.theme.muted_style());
            rows.extend(yi_tui::wrap::wrap_line(&line, self.width, ""));
        }
        if let Some(whole) = self.screen.whole() {
            rows.push(Line::default());
            for (n, held, taken) in [
                (1, &whole.yours, Side::Yours),
                (2, &whole.theirs, Side::Theirs),
            ] {
                let text = held_text(held);
                let settled = whole.answer.as_ref().map(|answer| *answer == taken);
                rows.extend(self.card(n, &text, settled));
            }
            return (rows, 0..0);
        }
        let cards = self.list(&mut rows);
        if let Some(spot) = self.screen.shown() {
            rows.push(Line::default());
            let answer = spot.piece.answer.as_ref();
            for (n, text, taken) in [
                (1, &spot.sides.yours, Side::Yours),
                (2, &spot.sides.theirs, Side::Theirs),
            ] {
                let settled = answer.map(|answer| *answer == taken || *answer == Side::Both);
                rows.extend(self.card(n, &flush(text), settled));
            }
        }
        let cards = cards..rows.len();
        rows.push(Line::default());
        let head = "─ Result · what gets saved ";
        let rule = "─".repeat(self.width.saturating_sub(Line::from(head).width()));
        rows.push(Line::styled(
            format!("{head}{rule}"),
            self.theme.muted_style(),
        ));
        rows.extend(self.result());
        (rows, cards)
    }

    fn list(&self, rows: &mut Vec<Line<'static>>) -> usize {
        let mut cards = 0;
        let spots = yi_types::settle::spots(self.screen.pieces());
        let names: Vec<String> = spots.iter().map(|spot| lines_of(&spot.lines)).collect();
        let widest = names.iter().map(|name| name.chars().count()).max();
        let mut clash = 0_usize;
        for (spot, name) in spots.iter().zip(&names) {
            let (done, said) = self.screen.row(spot);
            let here = spot.piece.is_clash() && clash == self.screen.at();
            clash = clash.saturating_add(usize::from(spot.piece.is_clash()));
            if here {
                cards = rows.len();
            }
            let (mark, tone) = match (done, spot.piece.is_clash()) {
                (true, true) => ("✓ ", Style::default().fg(self.theme.success)),
                (true, false) => ("✓ ", self.theme.muted_style()),
                (false, _) => ("● ", self.strong()),
            };
            let good = Style::default().fg(self.theme.success);
            let was = if done {
                spot.piece.now.lines().next()
            } else {
                spot.sides.was.lines().next()
            };
            let was = was.unwrap_or_default().trim();
            let was = match (done, was.is_empty()) {
                (_, true) => String::new(),
                (true, false) if spot.piece.is_clash() => format!("  {was}"),
                (true, false) => String::new(),
                (false, false) => format!("  was {was}"),
            };
            let pad = widest.unwrap_or(0);
            let mut line = Line::from(vec![
                Span::styled(mark, if done { good } else { self.strong() }),
                Span::styled(format!("{name:<pad$}"), self.strong()),
                Span::styled(format!("  {said}"), tone),
            ]);
            let room = self.width.saturating_sub(line.width());
            let cut = yi_tui::wrap::wrap_line(&Line::from(was), room.max(1), "");
            if let Some(first) = cut.into_iter().next().filter(|_| room > 8) {
                line.push_span(Span::styled(first.to_string(), self.theme.dim_style()));
            }
            if here {
                line = line.style(Style::default().bg(self.theme.selection_bg()));
            }
            rows.push(line);
        }
        cards
    }

    /// One side in a box, its key in the top edge. `settled` is whether it was the one taken.
    fn card(&self, key: u8, text: &str, settled: Option<bool>) -> Vec<Line<'static>> {
        let theme = self.theme;
        let edge = match settled {
            Some(true) => Style::default().fg(theme.success),
            _ => theme.dim_style(),
        };
        let result = self.screen.result();
        let (name, at) = match key {
            1 => ("Yours".to_owned(), result.yours_at),
            _ => (self.screen.whose().name(), result.theirs_at),
        };
        let chip = Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD | Modifier::REVERSED);
        let mut top = Line::from(vec![
            Span::styled("┌─", edge),
            Span::styled(format!(" {key} "), chip),
            Span::styled(format!(" {name} "), self.strong()),
        ]);
        if let Some(at) = at {
            top.push_span(Span::styled(
                format!("{} ", ago(at, self.now)),
                theme.muted_style(),
            ));
        }
        if settled == Some(true) {
            top.push_span(Span::styled("✓ used ", Style::default().fg(theme.success)));
        }
        let fill = self.width.saturating_sub(top.width()).saturating_sub(1);
        top.push_span(Span::styled(format!("{}┐", "─".repeat(fill)), edge));
        let mut rows = vec![top];
        let room = self.width.saturating_sub(4);
        let mut code = self.code(text);
        if code.is_empty() {
            code.push(Line::styled(
                "nothing here: these lines are gone",
                theme.muted_style(),
            ));
        }
        for line in code {
            for part in yi_tui::wrap::wrap_line(&line, room, "") {
                let pad = room.saturating_sub(part.width());
                let mut row = Line::from(Span::styled("│ ", edge));
                row.spans.extend(part.spans);
                row.push_span(" ".repeat(pad));
                row.push_span(Span::styled(" │", edge));
                rows.push(row);
            }
        }
        let foot = "─".repeat(self.width.saturating_sub(2));
        rows.push(Line::styled(format!("└{foot}┘"), edge));
        rows
    }

    fn result(&self) -> Vec<Line<'static>> {
        let theme = self.theme;
        let rows = self.screen.rows();
        let last = rows.iter().rev().find_map(|row| match row {
            Row::Line { number, .. } | Row::Open { number, .. } => Some(*number),
            Row::Fold(_) => None,
        });
        let wide = last.unwrap_or(1).to_string().len();
        let texts: Vec<&str> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Line { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        let mut code = self.code(&texts.join("\n")).into_iter();
        let mut out = Vec::new();
        for row in &rows {
            let (number, bar, line) = match row {
                Row::Fold(lines) => {
                    let said = format!("{:wide$}   {lines} lines", "");
                    out.push(Line::styled(said, theme.muted_style()));
                    continue;
                }
                Row::Open { number, at } => {
                    let said = if *at == self.screen.at() {
                        "press 1, 2, 3 or 4"
                    } else {
                        "still open"
                    };
                    let mut line = Line::from(vec![
                        Span::styled(format!("{number:>wide$}   "), theme.muted_style()),
                        Span::styled(said, self.strong()),
                    ]);
                    line.push_span(" ".repeat(self.width.saturating_sub(line.width())));
                    out.push(line.style(Style::default().bg(theme.selection_bg())));
                    continue;
                }
                Row::Line { number, tint, .. } => {
                    let bar = match tint {
                        Some(Tint::Yours | Tint::Own) => {
                            Span::styled("▎", Style::default().fg(theme.success))
                        }
                        Some(Tint::Theirs) => Span::styled("▎", Style::default().fg(theme.accent)),
                        None => Span::raw(" "),
                    };
                    (*number, bar, code.next().unwrap_or_default())
                }
            };
            let room = self.width.saturating_sub(wide).saturating_sub(3);
            for (n, part) in yi_tui::wrap::wrap_line(&line, room, "")
                .into_iter()
                .enumerate()
            {
                let number = match n {
                    0 => format!("{number:>wide$} "),
                    _ => " ".repeat(wide.saturating_add(1)),
                };
                let mut row = Line::from(vec![
                    Span::styled(number, theme.dim_style()),
                    bar.clone(),
                    Span::raw(" "),
                ]);
                row.spans.extend(part.spans);
                out.push(row);
            }
        }
        out
    }
}

/// What the foot says over the keys, and the keys.
pub(crate) fn foot(
    settling: &Settling,
    cmd: bool,
) -> Option<(String, Vec<(&'static str, String)>)> {
    if settling.writing {
        return None;
    }
    let screen = settling.clashes.screen.as_ref()?;
    let merging = screen.result().merging.as_deref();
    let said = match (screen.left(), merging) {
        (0, None) => "Nothing left to settle. Check the result, then save.".to_owned(),
        (0, Some(from)) => format!("Nothing left to settle here. Bring {from} in from the review."),
        (1, None) => "1 left before you can save".to_owned(),
        (left, None) => format!("{left} left before you can save"),
        (left, Some(from)) => format!("{left} left before {from} can come in"),
    };
    let theirs = match screen.whose() {
        Whose::File => "the file's".to_owned(),
        whose => whose.name(),
    };
    let mut keys = vec![("1", "yours".to_owned()), ("2", theirs)];
    let word = |key, what: &str| (key, what.to_owned());
    if screen.whole().is_none() {
        keys.extend([
            word("3", "both"),
            word("4", "neither"),
            word("e", "write my own"),
            word("a", "ask Yi"),
            word("n/N", "next, back"),
        ]);
    }
    keys.push(word("0", "start over"));
    if merging.is_none() {
        keys.push(word(if cmd { "⌘S" } else { "ctrl+s" }, "save"));
    }
    keys.push(word("esc", "back to the text"));
    Some((said, keys))
}
