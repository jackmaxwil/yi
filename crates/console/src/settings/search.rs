//! The model search of a settings row: a query over the daemon's `provider/id` list, matched
//! as `/model` matches, and the keys that move, narrow and save it.

use agent_client_protocol_schema::v2 as acp;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use serde_json::Value;

use ratatui::style::Modifier;
use ratatui::text::Line;
use yi_tui::colors::Theme;

use super::{Edit, Intent, Settings, commit, theme_list_open};

/// The models matching `query`, best first; every model, in the daemon's order, for no query.
pub(super) fn hits<'a>(models: &'a [String], query: &str) -> Vec<&'a String> {
    let mut found: Vec<(i32, usize, &String)> = models
        .iter()
        .enumerate()
        .filter_map(|(order, route)| {
            let matched = yi_tui::fuzzy::match_query(query, route)?;
            Some((matched.score, order, route))
        })
        .collect();
    found.sort_by_key(|(score, order, _)| (std::cmp::Reverse(*score), *order));
    found.into_iter().map(|(_, _, route)| route).collect()
}

/// A whole id typed for a provider whose list is not in yet: it is row 0, above the matches, so
/// Enter saves it rather than a fuzzy match.
pub(super) fn typed<'a>(settings: &Settings, query: &'a str) -> Option<&'a str> {
    let id = query.trim();
    let (provider, model) = id.split_once('/')?;
    let unlisted = settings.asking.iter().any(|asked| asked == provider);
    let whole = !model.is_empty() && !id.contains(char::is_whitespace);
    (unlisted && whole && !settings.models.iter().any(|route| route == id)).then_some(id)
}

pub(super) fn key(
    settings: &mut Settings,
    key: KeyEvent,
    options: &[acp::SessionConfigOption],
    (mut query, mut cursor): (String, usize),
) -> Intent {
    let listed = hits(&settings.models, &query);
    let above = usize::from(self::typed(settings, &query).is_some());
    let rows = listed.len().saturating_add(above).max(1);
    match key.code {
        KeyCode::Enter => {
            let typed = query.trim();
            let whole = typed.contains('/') && !typed.contains(char::is_whitespace);
            let at = cursor.checked_sub(above).and_then(|at| listed.get(at));
            let chosen = match at {
                Some(route) => Some((*route).clone()),
                None => whole.then(|| typed.to_owned()),
            };
            return match chosen {
                Some(route) => commit(settings, options, Value::String(route)),
                None => {
                    settings.edit = Some(Edit::Search { query, cursor });
                    Intent::Note(
                        "no model matches; type provider/id to use one not listed".to_owned(),
                    )
                }
            };
        }
        KeyCode::Esc => return Intent::None,
        KeyCode::Up => cursor = cursor.checked_sub(1).unwrap_or(rows.saturating_sub(1)),
        KeyCode::Down => cursor = cursor.saturating_add(1) % rows,
        KeyCode::Backspace => {
            query.pop();
            cursor = 0;
        }
        KeyCode::Char(ch) => {
            query.push(ch);
            cursor = 0;
        }
        _ => {}
    }
    settings.edit = Some(Edit::Search { query, cursor });
    Intent::None
}

/// The open theme list under its row: the first name shown, how many, and how many exist.
pub(super) fn list_span(settings: &Settings) -> Option<(usize, usize, usize)> {
    let (cursor, total) = match &settings.edit {
        Some(Edit::Pick { options, cursor }) => {
            theme_list_open(settings)?;
            (*cursor, options.len())
        }
        Some(Edit::Search { query, cursor }) => (*cursor, hits(&settings.models, query).len()),
        _ => return None,
    };
    let (start, shown) = yi_tui::popup::window(cursor, total);
    Some((start, shown, total))
}

pub(super) fn list_height(settings: &Settings) -> usize {
    list_span(settings).map_or(0, |(_, shown, total)| shown + usize::from(shown < total))
}

pub(super) fn listed(
    settings: &Settings,
    start: usize,
    shown: usize,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let (options, cursor): (Vec<&String>, &usize) = match &settings.edit {
        Some(Edit::Pick { options, cursor }) => (options.iter().collect(), cursor),
        Some(Edit::Search { query, cursor }) => (hits(&settings.models, query), cursor),
        _ => return Vec::new(),
    };
    let row = |(index, name): (usize, &String)| {
        let (mark, style) = if index == *cursor {
            ("▸", theme.accent_style().add_modifier(Modifier::BOLD))
        } else {
            (" ", theme.muted_style())
        };
        Line::styled(format!("      {mark} {name}"), style)
    };
    options
        .into_iter()
        .enumerate()
        .skip(start)
        .take(shown)
        .map(row)
        .collect()
}
