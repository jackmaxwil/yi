use ratatui::text::{Line, Span};
use serde_json::Value;

use crate::cell::ToolCell;
use crate::colors::Theme;
use crate::hits::{
    OFFER_HERE_PREFIX, OFFER_NEW_PREFIX, OfferAction, OfferTarget, SESSION_ACTION_PREFIX,
    SessionAction,
};

pub(crate) fn offer_label(action: &OfferAction, index: usize) -> String {
    let number = index / 2 + 1;
    match action.target {
        OfferTarget::Here => format!("{OFFER_HERE_PREFIX} {} here [{number}]", action.title),
        OfferTarget::NewParent => format!(
            "{OFFER_NEW_PREFIX} {} in a new parent [{number}]",
            action.title
        ),
    }
}

impl ToolCell {
    pub fn session_actions(&self) -> Vec<SessionAction> {
        let Some(rows) = self.details.get("sessions").and_then(Value::as_array) else {
            return Vec::new();
        };
        rows.iter()
            .filter_map(|row| {
                let id = row.get("id")?.as_str()?.to_owned();
                let title = row
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("untitled")
                    .to_owned();
                let cwd = row.get("cwd").and_then(Value::as_str).map(str::to_owned);
                let prompt = row.get("prompt").and_then(Value::as_str).map(str::to_owned);
                Some(SessionAction {
                    id,
                    title,
                    cwd,
                    prompt,
                })
            })
            .collect()
    }

    pub(crate) fn session_action_lines(&self, theme: &Theme) -> Vec<Line<'static>> {
        self.session_actions()
            .into_iter()
            .map(|action| {
                Line::from(vec![Span::styled(
                    format!("{SESSION_ACTION_PREFIX} {}", action.title),
                    theme.accent_style(),
                )])
            })
            .collect()
    }

    pub fn offer_actions(&self) -> Vec<OfferAction> {
        let Some(rows) = self.details.get("offers").and_then(Value::as_array) else {
            return Vec::new();
        };
        let mut actions = Vec::new();
        for row in rows {
            let title = row
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("untitled")
                .to_owned();
            let prompt = row
                .get("prompt")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            for target in [OfferTarget::Here, OfferTarget::NewParent] {
                actions.push(OfferAction {
                    title: title.clone(),
                    prompt: prompt.clone(),
                    target,
                });
            }
        }
        actions
    }

    pub(crate) fn offer_action_lines(&self, width: usize, theme: &Theme) -> Vec<Line<'static>> {
        let mut rows = Vec::new();
        for (index, action) in self.offer_actions().into_iter().enumerate() {
            if action.target == OfferTarget::Here {
                rows.push(Line::styled(
                    "Model proposal (control characters escaped):",
                    theme.muted_style(),
                ));
                let visible: String = action
                    .prompt
                    .chars()
                    .flat_map(|ch| {
                        if ch != '\n' && (ch.is_control() || yi_runtime::ext::bidi_control(ch)) {
                            ch.escape_default()
                                .collect::<String>()
                                .chars()
                                .collect::<Vec<_>>()
                        } else {
                            vec![ch]
                        }
                    })
                    .collect();
                for line in visible.split('\n') {
                    rows.extend(crate::wrap::hard_wrap(
                        &Line::raw(line.to_owned()),
                        width,
                        &Span::raw(""),
                    ));
                }
            }
            rows.push(Line::styled(
                offer_label(&action, index),
                theme.accent_style(),
            ));
        }
        rows
    }
}

impl ToolCell {
    pub(crate) fn action_lines(&self, width: usize, theme: &Theme) -> Vec<Line<'static>> {
        self.session_action_lines(theme)
            .into_iter()
            .chain(self.offer_action_lines(width, theme))
            .collect()
    }
}
