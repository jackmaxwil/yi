use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use yi_types::secret::{Custody, SecretName, SecretValue};

use crate::app::{Bottom, Command, CommandSender};
use crate::cell::Cell;
use crate::colors::Theme;
use crate::keymap::{KeyCodeValue, SingleKey};
use crate::popup::{BottomView, PopupResult};

pub(crate) enum Phase {
    Typing,
    Peeking,
    Keeping,
    Failed(String),
}

pub(crate) struct SecretView {
    name: SecretName,
    value: SecretValue,
    phase: Phase,
    host: Option<String>,
    header: Option<String>,
    custody: Custody,
    pasted: bool,
    tx: CommandSender,
}

impl SecretView {
    pub(crate) fn new(name: SecretName, tx: CommandSender) -> Self {
        let (host, header) = yi_types::secret::host_header(name.as_str());
        let custody = if host.is_some() {
            Custody::Wire
        } else {
            Custody::Box
        };
        Self {
            name,
            value: SecretValue::new(String::new()),
            phase: Phase::Typing,
            host,
            header,
            custody,
            pasted: false,
            tx,
        }
    }

    pub(crate) fn fail(&mut self, reason: String) {
        self.phase = Phase::Failed(reason);
    }

    fn keep(&mut self) {
        let trimmed = self.value.expose().trim();
        if trimmed.is_empty() {
            self.phase = Phase::Failed("a secret needs a value".to_owned());
            return;
        }
        let value = SecretValue::new(trimmed);
        let _ = self.tx.send(Command::KeepSecret {
            name: self.name.clone(),
            value,
        });
        self.phase = Phase::Keeping;
    }

    fn dots(&self) -> String {
        let count = self.value.expose().chars().count();
        let mut out = String::new();
        for (index, _) in (0..count).enumerate() {
            if index > 0 && index % 5 == 0 {
                out.push(' ');
            }
            out.push('•');
        }
        out
    }

    fn preview(&self) -> String {
        let chars: Vec<char> = self.value.expose().chars().collect();
        if chars.len() <= 8 {
            return self.dots();
        }
        let head: String = chars.iter().take(4).collect();
        let tail: String = chars.iter().skip(chars.len().saturating_sub(4)).collect();
        format!("{head}…{tail}")
    }

    fn row(content: Line<'static>, width: usize, theme: &Theme) -> Line<'static> {
        crate::tree::row(content.spans, width.saturating_sub(4), theme, None)
    }

    fn destination(&self) -> String {
        let goes = match (&self.host, &self.header) {
            (Some(host), Some(header)) => format!(
                "Commands to {host} get it from Yi, in the {header} header; Yi does not show it to the model. Kept in the keychain."
            ),
            _ => "Box custody: the value is passed to a contained command, and Yi does not show it to the model. Keep it only if the command needs it.".to_owned(),
        };
        format!("{goes} {}", yi_types::secret::KEYCHAIN_ASKS)
    }

    fn options(&self, theme: &Theme) -> Line<'static> {
        let selected = Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD);
        let quiet = theme.muted_style();
        Line::from(vec![
            Span::styled("› Keep (enter)", selected),
            Span::styled("     ", quiet),
            Span::styled("Tab peek", quiet),
            Span::styled("     ", quiet),
            Span::styled("Cancel (esc)", quiet),
        ])
    }
}

impl BottomView for SecretView {
    fn lines(&self, width: usize, theme: &Theme) -> Vec<Line<'static>> {
        let top = crate::tree::top_border(width, "Add a secret", theme);
        let bottom = crate::tree::bottom_border(width, theme);
        let name_style = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
        let place = match &self.host {
            Some(host) => format!("wire · {host}"),
            None => "box custody".to_owned(),
        };
        let mut out = vec![top];
        out.push(Self::row(
            Line::from(vec![
                Span::styled(self.name.as_str().to_owned(), name_style),
                Span::styled(format!("     {place}"), theme.muted_style()),
            ]),
            width,
            theme,
        ));
        out.push(Self::row(Line::from(""), width, theme));
        let shown = if matches!(self.phase, Phase::Peeking) {
            self.preview()
        } else {
            self.dots()
        };
        let count = self.value.expose().chars().count();
        out.push(Self::row(
            Line::from(vec![
                Span::styled("Value  ", theme.muted_style()),
                Span::styled(shown, Style::default().fg(theme.text)),
                Span::styled(format!("   {count} chars"), theme.muted_style()),
            ]),
            width,
            theme,
        ));
        let note = if self.pasted {
            "pasted · tab to peek, any other key masks again"
        } else {
            "typed · tab to peek"
        };
        out.push(Self::row(
            Line::from(Span::styled(note.to_owned(), theme.dim_style())),
            width,
            theme,
        ));
        out.push(Self::row(Line::from(""), width, theme));
        for raw in crate::wrap::wrap_line(
            &Line::from(Span::styled(
                self.destination(),
                if matches!(self.custody, Custody::Box) {
                    Style::default().fg(theme.warning)
                } else {
                    theme.muted_style()
                },
            )),
            width.saturating_sub(4),
            "",
        ) {
            out.push(Self::row(raw, width, theme));
        }
        out.push(Self::row(Line::from(""), width, theme));
        match &self.phase {
            Phase::Keeping => out.push(Self::row(
                Line::from(Span::styled(
                    "keeping it…".to_owned(),
                    Style::default().fg(theme.accent),
                )),
                width,
                theme,
            )),
            Phase::Failed(reason) => out.push(Self::row(
                Line::from(Span::styled(
                    format!("✕ {reason} · the value is still here, edit it and press enter"),
                    Style::default().fg(theme.error),
                )),
                width,
                theme,
            )),
            Phase::Typing | Phase::Peeking => {
                out.push(Self::row(self.options(theme), width, theme));
            }
        }
        out.push(bottom);
        out
    }

    fn handle_key(&mut self, key: &SingleKey) -> PopupResult {
        if matches!(self.phase, Phase::Keeping) {
            return PopupResult::Open;
        }
        if key.code != KeyCodeValue::Tab && !matches!(self.phase, Phase::Typing) {
            self.phase = Phase::Typing;
        }
        match key.code {
            KeyCodeValue::Esc => PopupResult::Close,
            KeyCodeValue::Enter => {
                self.keep();
                PopupResult::Open
            }
            KeyCodeValue::Tab => {
                self.phase = if matches!(self.phase, Phase::Peeking) {
                    Phase::Typing
                } else {
                    Phase::Peeking
                };
                PopupResult::Open
            }
            KeyCodeValue::Backspace if !key.ctrl && !key.alt => {
                let _ = self.value.pop();
                PopupResult::Open
            }
            KeyCodeValue::Char(c) if !key.ctrl && !key.alt => {
                self.value.push(c);
                PopupResult::Open
            }
            _ => PopupResult::Open,
        }
    }

    fn paste(&mut self, text: &str) {
        let lines = text.trim().lines().count();
        if lines > 1 {
            let why = format!("nothing pasted: a secret is one line, and this has {lines}");
            return self.phase = Phase::Failed(why);
        }
        for c in crate::popup::one_line(text).chars() {
            self.value.push(c);
        }
        self.pasted = true;
        self.phase = Phase::Typing;
    }
}

impl crate::app::App {
    pub(crate) fn open_secret(&mut self, name: SecretName, tx: CommandSender) {
        self.bottom = Some(Bottom::Secret(SecretView::new(name, tx)));
        self.scheduler.request();
    }

    pub(crate) fn secret_outcome(&mut self, ok: bool, text: &str) {
        if ok {
            self.bottom = None;
            self.bottom_rect = None;
        } else if let Some(Bottom::Secret(view)) = &mut self.bottom {
            view.fail(text.to_owned());
            self.scheduler.request();
            return;
        }
        self.commit_cell(&Cell::SecretOutcome {
            ok,
            text: text.to_owned(),
        });
        self.scheduler.request();
    }
}

#[cfg(test)]
mod tests {
    use crate::colors::{ColorTier, Theme};
    use crate::keymap::{KeyCodeValue, SingleKey};
    use crate::popup::BottomView;

    use super::{SecretName, SecretView};

    const VALUE: &str = "ghp_abcdefghijklmnopqrstuvwxyz";

    fn view(
        name: &str,
    ) -> (
        SecretView,
        tokio::sync::mpsc::UnboundedReceiver<crate::app::Command>,
    ) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (SecretView::new(SecretName::parse(name).unwrap(), tx), rx)
    }

    fn key(code: KeyCodeValue) -> SingleKey {
        SingleKey {
            code,
            ctrl: false,
            alt: false,
            shift: false,
        }
    }

    fn type_value(view: &mut SecretView, value: &str) {
        for c in value.chars() {
            view.handle_key(&key(KeyCodeValue::Char(c)));
        }
    }

    fn drawn(view: &SecretView, theme: &Theme) -> String {
        view.lines(100, theme)
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn every_state_shows_the_name_and_none_of_the_value() {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let (mut card, _rx) = view("github.token");
        type_value(&mut card, VALUE);
        let mut text = drawn(&card, &theme);
        assert!(text.contains("github.token"), "{text}");
        assert!(text.contains("••••• •••••"), "{text}");
        assert!(!text.contains(VALUE), "{text}");

        card.handle_key(&key(KeyCodeValue::Tab));
        text = drawn(&card, &theme);
        assert!(!text.contains(VALUE), "{text}");
        assert!(text.contains('…'), "{text}");

        card.fail("keychain refused".to_owned());
        text = drawn(&card, &theme);
        assert!(text.contains("keychain refused"), "{text}");
        assert!(!text.contains(VALUE), "{text}");

        card.handle_key(&key(KeyCodeValue::Enter));
        text = drawn(&card, &theme);
        assert!(text.contains("keeping it"), "{text}");
        assert!(!text.contains(VALUE), "{text}");
    }

    #[test]
    fn the_destination_is_visible_before_enter() {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let (card, _rx) = view("github.token");
        let text = drawn(&card, &theme);
        assert!(text.contains("api.github.com"), "{text}");
        assert!(text.contains("Authorization: token {}"), "{text}");
        assert!(text.contains("get it from Yi"), "{text}");
        assert!(text.contains("Any program you run can read it"), "{text}");
        assert!(text.contains("› Keep"), "{text}");
    }

    #[test]
    fn a_name_without_a_host_warns_about_box_custody() {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let (card, _rx) = view("jwt");
        let text = drawn(&card, &theme);
        assert!(text.contains("box custody"), "{text}");
        assert!(text.contains("does not show it to the model"), "{text}");
        assert!(text.contains("Any program you run can read it"), "{text}");
    }

    /// Dies with a key of several lines joined by spaces, which the keychain then keeps broken.
    #[test]
    fn a_pasted_value_of_several_lines_is_refused() {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let (mut card, mut rx) = view("github.token");
        card.paste("-----BEGIN KEY-----\r\nabc\r\n-----END KEY-----\n");
        assert!(drawn(&card, &theme).contains("nothing pasted: a secret is one line"));
        card.handle_key(&key(KeyCodeValue::Enter));
        assert!(rx.try_recv().is_err(), "a broken key was kept");
        card.paste("ghp_1\n");
        card.handle_key(&key(KeyCodeValue::Enter));
        assert!(rx.try_recv().is_ok(), "one line and its break is one line");
    }

    #[test]
    fn an_empty_value_stays_in_the_card() {
        let theme = Theme::new(ColorTier::TrueColor, true);
        let (mut card, mut rx) = view("github.token");
        card.handle_key(&key(KeyCodeValue::Enter));
        assert!(rx.try_recv().is_err(), "an empty keep sent a command");
        assert!(drawn(&card, &theme).contains("needs a value"));
    }
}
