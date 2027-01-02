use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use yi_types::model::{Effort, Model};

use crate::app::{App, Bottom};
use crate::cell::Cell;
use crate::colors::Theme;
use crate::keymap::{KeyCodeValue, SingleKey};
use crate::popup::{BottomMouse, BottomView, PopupResult};

const DEFAULT_VISIBLE: usize = 8;
const MORE: &str = "↑ More reasoning…";
const MRU_LEN: usize = 8;
/// Invariant: recency lifts a match by at most one word-boundary bonus, so a clearly better
/// match (a longer run, an exact id) still outranks a model picked a moment ago.
const MRU_BONUS: i32 = 8;

/// The advanced tiers are reachable only from the picker's [`MORE`] row, so no
/// keystroke can bill the top tier by accident.
pub fn cycle_efforts(model: &Model) -> Vec<Effort> {
    model
        .supported_efforts()
        .into_iter()
        .filter(|effort| !effort.is_advanced())
        .collect()
}

fn advanced_efforts(model: &Model) -> Vec<Effort> {
    model
        .supported_efforts()
        .into_iter()
        .filter(|effort| effort.is_advanced())
        .collect()
}

/// An unadvertised `current` anchors to the clamp, never to a guessed rung.
pub fn step_effort(model: &Model, current: Effort, up: bool) -> Option<Effort> {
    let choices = cycle_efforts(model);
    let anchor = if choices.contains(&current) {
        current
    } else {
        model.clamp_effort(current)
    };
    let index = choices.iter().position(|effort| *effort == anchor)?;
    if up {
        choices.get(index.saturating_add(1)).copied()
    } else {
        index.checked_sub(1).and_then(|at| choices.get(at)).copied()
    }
}

pub fn advanced_hint(model: &Model) -> Option<String> {
    let names: Vec<String> = advanced_efforts(model)
        .iter()
        .map(Effort::to_string)
        .collect();
    (!names.is_empty()).then(|| format!("{} under /model → {MORE}", names.join(" and ")))
}

fn selector(model: &Model) -> String {
    format!("{}/{}", model.provider, model.id)
}

fn mru_order(session: &[String]) -> Vec<String> {
    let mut order = session.to_vec();
    for key in remembered() {
        if !order.contains(&key) {
            order.push(key);
        }
    }
    order.truncate(MRU_LEN);
    order
}

fn promote(list: &mut Vec<String>, key: String) {
    list.retain(|seen| *seen != key);
    list.insert(0, key);
    list.truncate(MRU_LEN);
}

fn remembered() -> Vec<String> {
    let Some(home) = crate::theme_file::home() else {
        return Vec::new();
    };
    yi_runtime::settings::user_config(&home)
        .and_then(|config| config.models)
        .and_then(|roles| roles.recent)
        .unwrap_or_default()
}

/// Best effort: an unwritable config keeps this session's picks and loses only the next one's.
fn remember(key: &str) {
    let mut order = mru_order(&[]);
    promote(&mut order, key.to_owned());
    let Some(home) = crate::theme_file::home() else {
        return;
    };
    let leaf = vec!["models", "recent"];
    let _ = yi_runtime::settings::write(&home, &[(leaf, serde_json::Value::from(order))]);
}

/// `Some` once a model is picked: it, and whether advanced tiers are showing.
type Stage = Option<(Model, bool)>;
struct ModelHit {
    model: usize,
    indices: Vec<usize>,
}

pub struct ModelPopup {
    stage: Stage,
    kitty: bool,
    query: String,
    models: Vec<Model>,
    mru: Vec<String>,
    filtered: Vec<ModelHit>,
    current: String,
    effort: Effort,
    selected: usize,
    scroll: usize,
    max_visible: usize,
    saved_cursor: (usize, usize),
    hovered: Option<usize>,
    /// Drained by the event loop, which owns the session.
    pub chosen: Option<(Model, Effort)>,
}

fn sort_models(models: &mut [Model], mru: &[String]) {
    models.sort_by_cached_key(|model| {
        let key = selector(model);
        (
            mru.iter()
                .position(|seen| *seen == key)
                .unwrap_or(usize::MAX),
            key,
        )
    });
}

impl ModelPopup {
    pub fn new(
        models: Vec<Model>,
        current: &Model,
        effort: Effort,
        mru: &[String],
        kitty: bool,
    ) -> Self {
        let mut models = models;
        sort_models(&mut models, mru);
        let current = selector(current);
        let selected = models
            .iter()
            .position(|model| selector(model) == current)
            .unwrap_or(0);
        let mut popup = Self {
            stage: None,
            kitty,
            query: String::new(),
            models,
            mru: mru.to_vec(),
            filtered: Vec::new(),
            current,
            effort,
            selected,
            scroll: 0,
            max_visible: DEFAULT_VISIBLE,
            saved_cursor: (selected, 0),
            hovered: None,
            chosen: None,
        };
        popup.refresh_filtered();
        let total = popup.models.len();
        popup.ensure_visible(total);
        popup
    }

    pub fn set_max_visible(&mut self, rows: usize) {
        self.max_visible = rows.max(1);
        let total = self.rows();
        self.ensure_visible(total);
    }

    /// Invariant: a late discovery keeps the query and the row the user was on.
    pub fn replace_models(&mut self, mut models: Vec<Model>) {
        let selected = self
            .stage
            .is_none()
            .then(|| self.selected_model())
            .flatten()
            .map(|model| selector(&model));
        sort_models(&mut models, &self.mru);
        self.models = models;
        self.refresh_filtered();
        if let Some(selected) = selected
            && let Some(index) = self.filtered.iter().position(|hit| {
                self.models
                    .get(hit.model)
                    .is_some_and(|model| selector(model) == selected)
            })
        {
            self.selected = index;
        }
        if self.stage.is_none() {
            let total = self.rows();
            self.ensure_visible(total);
        }
    }

    fn ensure_visible(&mut self, total: usize) {
        if total == 0 {
            self.selected = 0;
            self.scroll = 0;
            return;
        }
        let last = total.saturating_sub(1);
        self.selected = self.selected.min(last);
        let max_scroll = total.saturating_sub(self.max_visible);
        self.scroll = self.scroll.min(max_scroll);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll.saturating_add(self.max_visible) {
            self.scroll = self
                .selected
                .saturating_add(1)
                .saturating_sub(self.max_visible);
        }
    }

    fn refresh_filtered(&mut self) {
        let mut hits: Vec<(i32, usize, Vec<usize>)> = self
            .models
            .iter()
            .enumerate()
            .filter_map(|(ord, model)| {
                let sel = selector(model);
                let bonus = self.mru_bonus(&sel);
                let haystack = if model.name.is_empty() || model.name == model.id {
                    sel
                } else {
                    format!("{sel} {}", model.name)
                };
                let matched = crate::fuzzy::match_query(&self.query, &haystack)?;
                Some((matched.score.saturating_add(bonus), ord, matched.indices))
            })
            .collect();
        hits.sort_by_key(|(score, ord, _)| (std::cmp::Reverse(*score), *ord));
        self.filtered = hits
            .into_iter()
            .map(|(_, model, indices)| ModelHit { model, indices })
            .collect();
    }

    fn mru_bonus(&self, key: &str) -> i32 {
        let Some(rank) = self.mru.iter().position(|seen| seen == key) else {
            return 0;
        };
        MRU_BONUS.saturating_sub(i32::try_from(rank).unwrap_or(MRU_BONUS))
    }

    fn filtered_hits(&self) -> impl Iterator<Item = (&Model, &[usize])> {
        self.filtered.iter().filter_map(|hit| {
            self.models
                .get(hit.model)
                .map(|model| (model, hit.indices.as_slice()))
        })
    }

    /// One logo key per visible row while models are listed; none in the effort stage.
    pub fn visible_keys(&self) -> Vec<String> {
        match &self.stage {
            None => self
                .filtered_hits()
                .skip(self.scroll)
                .take(self.max_visible)
                .map(|(model, _)| crate::logos::key_for(&model.provider, &model.id))
                .collect(),
            Some(_) => Vec::new(),
        }
    }

    fn selected_model(&self) -> Option<Model> {
        let hit = self.filtered.get(self.selected)?;
        self.models.get(hit.model).cloned()
    }

    fn efforts(model: &Model, advanced: bool) -> (Vec<Effort>, bool) {
        if advanced {
            (advanced_efforts(model), false)
        } else {
            (cycle_efforts(model), !advanced_efforts(model).is_empty())
        }
    }

    fn rows(&self) -> usize {
        match &self.stage {
            None => self.filtered.len(),
            Some((model, advanced)) => {
                let (rows, more) = Self::efforts(model, *advanced);
                rows.len().saturating_add(usize::from(more))
            }
        }
    }

    fn step_back(&mut self) -> PopupResult {
        match self.stage.take() {
            None => PopupResult::Close,
            Some((model, true)) => {
                let (rows, _) = Self::efforts(&model, false);
                self.selected = rows.len();
                self.scroll = 0;
                self.stage = Some((model, false));
                PopupResult::Open
            }
            Some((_, false)) => {
                let (saved_selected, saved_scroll) = self.saved_cursor;
                self.selected = saved_selected;
                self.scroll = saved_scroll;
                let total = self.rows();
                self.ensure_visible(total);
                PopupResult::Open
            }
        }
    }

    fn reset_filter_cursor(&mut self) {
        self.refresh_filtered();
        self.selected = 0;
        self.scroll = 0;
    }
    fn delete_word(&mut self) {
        while self.query.ends_with(char::is_whitespace) {
            self.query.pop();
        }
        while self
            .query
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace())
        {
            self.query.pop();
        }
        self.reset_filter_cursor();
    }

    fn enter(&mut self) -> PopupResult {
        match &self.stage {
            None => {
                let Some(model) = self.selected_model() else {
                    return PopupResult::Close;
                };
                let (rows, more) = Self::efforts(&model, false);
                if rows.len() <= 1 && !more {
                    let effort = model.clamp_effort(self.effort);
                    self.chosen = Some((model, effort));
                    return PopupResult::Close;
                }
                self.saved_cursor = (self.selected, self.scroll);
                let want = model.clamp_effort(self.effort);
                self.selected = rows.iter().position(|effort| *effort == want).unwrap_or(0);
                self.scroll = 0;
                self.stage = Some((model, false));
                PopupResult::Open
            }
            Some((model, advanced)) => {
                let (rows, more) = Self::efforts(model, *advanced);
                if more && self.selected == rows.len() {
                    self.stage = Some((model.clone(), true));
                    self.selected = 0;
                    self.scroll = 0;
                    return PopupResult::Open;
                }
                if let Some(effort) = rows.get(self.selected) {
                    self.chosen = Some((model.clone(), *effort));
                }
                PopupResult::Close
            }
        }
    }
}

/// Two cells the image covers on kitty; the glyph in the key's accent everywhere else.
fn slot(key: &str, kitty: bool, theme: &Theme) -> Span<'static> {
    if kitty && crate::logos::index(key).is_some() {
        return Span::styled("  ".to_owned(), Style::default().fg(theme.text));
    }
    let accent = crate::colors::accent(crate::colors::accent_index(key));
    Span::styled(crate::logos::glyph(key), Style::default().fg(accent))
}

fn row(label: String, selected: bool, theme: &Theme) -> Line<'static> {
    let style = if selected {
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.text)
    };
    Line::from(Span::styled(label, style))
}

fn format_price(value: &serde_json::Number) -> String {
    let raw = value.to_string();
    if raw.contains('.') {
        raw.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        raw
    }
}

fn model_meta(model: &Model) -> String {
    let mut parts = Vec::new();
    if model.context_window > 0 {
        parts.push(crate::status::fmt_tokens(model.context_window));
    }
    let in_val = model.cost.input.as_f64().unwrap_or(0.0);
    let out_val = model.cost.output.as_f64().unwrap_or(0.0);
    if in_val > 0.0 || out_val > 0.0 {
        parts.push(format!(
            "${}/${}",
            format_price(&model.cost.input),
            format_price(&model.cost.output)
        ));
    }
    if model.reasoning {
        parts.push("think".to_owned());
    }
    parts.join(" · ")
}

fn highlighted_label(
    label: &str,
    indices: &[usize],
    cap: usize,
    selected: bool,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let base = if selected {
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.text)
    };
    let hit_style = base
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    highlighted_spans(label, indices, cap, base, hit_style)
}

pub fn highlighted_spans(
    label: &str,
    indices: &[usize],
    cap: usize,
    base: Style,
    hit_style: Style,
) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    let mut buf = String::new();
    let mut cur_hit = false;
    for (idx, ch) in label.chars().take(cap).enumerate() {
        let is_hit = indices.binary_search(&idx).is_ok();
        if !buf.is_empty() && is_hit != cur_hit {
            spans.push(Span::styled(
                std::mem::take(&mut buf),
                if cur_hit { hit_style } else { base },
            ));
        }
        cur_hit = is_hit;
        buf.push(ch);
    }
    if !buf.is_empty() {
        spans.push(Span::styled(buf, if cur_hit { hit_style } else { base }));
    }
    spans
}

impl BottomView for ModelPopup {
    fn lines(&self, width: usize, theme: &Theme) -> Vec<Line<'static>> {
        match &self.stage {
            None => {
                let matched = self.filtered.len();
                let total = self.models.len();
                let start = self.scroll.min(matched.saturating_sub(self.max_visible));
                let shown = matched.saturating_sub(start).min(self.max_visible);
                let above = start;
                let below = matched.saturating_sub(start.saturating_add(shown));

                let mut badge = format!("{matched}/{total}");
                if above > 0 {
                    badge.push_str(&format!(" ↑{above}"));
                }
                if below > 0 {
                    badge.push_str(&format!(" ↓{below}"));
                }
                let left_text = format!(" model {}", self.query);
                let left_w = left_text.chars().count().saturating_add(1);
                let badge_w = badge.chars().count();
                let mut head_spans = vec![
                    Span::styled(left_text, Style::default().fg(theme.text)),
                    Span::styled("█", Style::default().fg(theme.accent)),
                ];
                if width > left_w.saturating_add(badge_w).saturating_add(2) {
                    let pad = width
                        .saturating_sub(left_w)
                        .saturating_sub(badge_w)
                        .saturating_sub(1);
                    head_spans.push(Span::raw(" ".repeat(pad)));
                    head_spans.push(Span::styled(badge, theme.dim_style()));
                }
                let mut out = vec![Line::from(head_spans)];

                if matched == 0 {
                    out.push(Line::from(Span::styled(
                        "   no matching models",
                        theme.dim_style(),
                    )));
                    return out;
                }

                let cap = width.saturating_sub(7);
                for (at, (model, indices)) in
                    self.filtered_hits().skip(start).take(shown).enumerate()
                {
                    let label = selector(model);
                    let mark = if label == self.current { '›' } else { ' ' };
                    let meta = model_meta(model);
                    let meta_w = meta.chars().count();
                    let label_len = label.chars().count();
                    let show_meta = !meta.is_empty()
                        && width
                            > 7usize
                                .saturating_add(label_len)
                                .saturating_add(meta_w)
                                .saturating_add(2);
                    let key = crate::logos::key_for(&model.provider, &model.id);
                    let idx = start.saturating_add(at);
                    let selected = idx == self.selected;
                    let hovered = !selected && self.hovered == Some(idx);
                    let mut line = row(" ".to_owned(), selected, theme);
                    line.spans.push(slot(&key, self.kitty, theme));
                    line.spans
                        .extend(row(format!(" {mark} "), selected, theme).spans);
                    line.spans
                        .extend(highlighted_label(&label, indices, cap, selected, theme));
                    if show_meta {
                        let used = 6usize.saturating_add(label_len.min(cap));
                        let pad = width
                            .saturating_sub(used)
                            .saturating_sub(meta_w)
                            .saturating_sub(1);
                        line.spans.push(Span::raw(" ".repeat(pad)));
                        line.spans.push(Span::styled(meta, theme.dim_style()));
                    }
                    if hovered {
                        let bg = theme.selection_bg();
                        for span in &mut line.spans {
                            span.style = span.style.bg(bg);
                        }
                    }
                    out.push(line);
                }
                out
            }
            Some((model, advanced)) => {
                let (rows, more) = Self::efforts(model, *advanced);
                let head = format!(
                    " ← reasoning for {}{}",
                    selector(model),
                    if *advanced { " · higher usage" } else { "" }
                );
                let mut out = vec![row(head, false, theme)];
                for (at, effort) in rows.iter().enumerate() {
                    let mut line = row(format!("   {effort}"), at == self.selected, theme);
                    if at != self.selected && self.hovered == Some(at) {
                        let bg = theme.selection_bg();
                        for span in &mut line.spans {
                            span.style = span.style.bg(bg);
                        }
                    }
                    out.push(line);
                }
                if more {
                    let mut line = row(format!(" {MORE}"), self.selected == rows.len(), theme);
                    if self.selected != rows.len() && self.hovered == Some(rows.len()) {
                        let bg = theme.selection_bg();
                        for span in &mut line.spans {
                            span.style = span.style.bg(bg);
                        }
                    }
                    out.push(line);
                }
                out
            }
        }
    }

    fn paste(&mut self, text: &str) {
        if self.stage.is_none() {
            self.query.push_str(&crate::popup::one_line(text));
            self.reset_filter_cursor();
        }
    }

    fn handle_key(&mut self, key: &SingleKey) -> PopupResult {
        let total = self.rows();
        let last = total.saturating_sub(1);
        let typing = self.stage.is_none();
        match key.code {
            KeyCodeValue::Esc => return self.step_back(),
            KeyCodeValue::Left if !typing => return self.step_back(),
            KeyCodeValue::Enter => return self.enter(),
            KeyCodeValue::Up => {
                self.selected = self.selected.saturating_sub(1);
                self.ensure_visible(total);
            }
            KeyCodeValue::Down => {
                self.selected = self.selected.saturating_add(1).min(last);
                self.ensure_visible(total);
            }
            KeyCodeValue::Char('p') if key.ctrl && !key.alt => {
                self.selected = self.selected.saturating_sub(1);
                self.ensure_visible(total);
            }
            KeyCodeValue::Char('n') if key.ctrl && !key.alt => {
                self.selected = self.selected.saturating_add(1).min(last);
                self.ensure_visible(total);
            }
            KeyCodeValue::PageUp => {
                self.selected = self.selected.saturating_sub(self.max_visible);
                self.ensure_visible(total);
            }
            KeyCodeValue::PageDown => {
                self.selected = self.selected.saturating_add(self.max_visible).min(last);
                self.ensure_visible(total);
            }
            KeyCodeValue::Home => {
                self.selected = 0;
                self.ensure_visible(total);
            }
            KeyCodeValue::End => {
                self.selected = last;
                self.ensure_visible(total);
            }
            KeyCodeValue::Char('u') if typing && key.ctrl && !key.alt => {
                self.query.clear();
                self.reset_filter_cursor();
            }
            KeyCodeValue::Char('w') if typing && key.ctrl && !key.alt => {
                self.delete_word();
            }
            KeyCodeValue::Backspace if typing => {
                self.query.pop();
                self.reset_filter_cursor();
            }
            KeyCodeValue::Space if typing && !key.ctrl && !key.alt => {
                self.query.push(' ');
                self.reset_filter_cursor();
            }
            KeyCodeValue::Char(character) if typing && !key.ctrl && !key.alt => {
                self.query.push(character);
                self.reset_filter_cursor();
            }
            _ => {}
        }
        PopupResult::Open
    }
}

impl ModelPopup {
    pub fn handle_mouse(&mut self, event: BottomMouse, area: ratatui::layout::Rect) -> PopupResult {
        let total = self.rows();
        match event {
            BottomMouse::ScrollUp => {
                if self.stage.is_none() {
                    self.scroll = self.scroll.saturating_sub(3);
                    self.hovered = None;
                }
                PopupResult::Open
            }
            BottomMouse::ScrollDown => {
                if self.stage.is_none() {
                    let max_scroll = total.saturating_sub(self.max_visible);
                    self.scroll = self.scroll.saturating_add(3).min(max_scroll);
                    self.hovered = None;
                }
                PopupResult::Open
            }
            BottomMouse::Moved(x, y) => {
                if !area.contains(ratatui::layout::Position::new(x, y)) {
                    self.hovered = None;
                    return PopupResult::Open;
                }
                let rel_y = usize::from(y.saturating_sub(area.y));
                self.hovered = if rel_y == 0 {
                    None
                } else {
                    let at = rel_y.saturating_sub(1);
                    if self.stage.is_none() {
                        let idx = self.scroll.saturating_add(at);
                        (at < self.max_visible && idx < total).then_some(idx)
                    } else {
                        (at < total).then_some(at)
                    }
                };
                PopupResult::Open
            }
            BottomMouse::Down(x, y) => {
                if !area.contains(ratatui::layout::Position::new(x, y)) {
                    return PopupResult::Close;
                }
                let rel_y = usize::from(y.saturating_sub(area.y));
                if rel_y == 0 {
                    return if self.stage.is_some() {
                        self.hovered = None;
                        self.step_back()
                    } else {
                        PopupResult::Open
                    };
                }
                let at = rel_y.saturating_sub(1);
                if self.stage.is_none() {
                    let idx = self.scroll.saturating_add(at);
                    if at < self.max_visible && idx < total {
                        self.selected = idx;
                        self.hovered = None;
                        return self.enter();
                    }
                } else if at < total {
                    self.selected = at;
                    self.hovered = None;
                    return self.enter();
                }
                PopupResult::Open
            }
        }
    }
}

/// Invariant: the TUI's mirror of the session's selection. The event loop is
/// the only writer back to the session, draining `pending`.
pub struct Selection {
    pub model: Model,
    pub effort: Effort,
    pub mru: Vec<String>,
    pub pending: Option<(Model, Effort)>,
}

impl Selection {
    pub fn new(model: Model) -> Self {
        Self {
            effort: model.clamp_effort(Effort::default()),
            mru: vec![selector(&model)],
            model,
            pending: None,
        }
    }

    pub fn select(&mut self, model: Model, effort: Effort) {
        let key = selector(&model);
        promote(&mut self.mru, key);
        self.model = model.clone();
        self.effort = effort;
        self.pending = Some((model, effort));
    }

    /// `None` on one model used: the whole catalog is the picker's job.
    fn next_model(&self, forward: bool) -> Option<Model> {
        if self.mru.len() < 2 {
            return None;
        }
        let key = selector(&self.model);
        let at = self.mru.iter().position(|seen| *seen == key).unwrap_or(0);
        let len = self.mru.len();
        let step = if forward { 1 } else { len.saturating_sub(1) };
        let (provider, id) = self
            .mru
            .get(at.saturating_add(step) % len)?
            .split_once('/')?;
        yi_runtime::resolve_model(provider, id)
    }
}

/// The catalog's entry, or a stub naming what the wire said when the catalog has none.
pub fn model_or_stub(provider: &str, id: &str) -> Model {
    yi_runtime::resolve_model(provider, id).unwrap_or_else(|| Model {
        id: id.to_owned(),
        name: id.to_owned(),
        api: provider.to_owned(),
        provider: provider.to_owned(),
        base_url: String::new(),
        reasoning: false,
        input: Vec::new(),
        cost: yi_types::model::ModelCost {
            input: 0.into(),
            output: 0.into(),
            cache_read: 0.into(),
            cache_write: 0.into(),
            tiers: None,
        },
        context_window: 0,
        max_tokens: 0,
        compat: None,
        thinking_level_map: None,
        headers: None,
        read_timeout_secs: None,
    })
}

impl App {
    pub(crate) fn open_model_picker(&mut self) {
        let current = self.selection.model.clone();
        let mut popup = ModelPopup::new(
            yi_runtime::pickable_models_cached(&current),
            &current,
            self.selection.effort,
            &mru_order(&self.selection.mru),
            self.kitty,
        );
        popup.set_max_visible((self.rows / 2).clamp(4, 12));
        self.bottom = Some(Bottom::Model(Box::new(popup)));
        if self.model_discovery.is_none() {
            let (tx, rx) = std::sync::mpsc::channel();
            let _the_cached_list_stays = std::thread::Builder::new().spawn(move || {
                let _ = tx.send(yi_runtime::pickable_models(&current));
            });
            self.model_discovery = Some(rx);
        }
        self.scheduler.request();
    }

    pub(crate) fn poll_model_picker(&mut self) {
        let Some(rx) = self.model_discovery.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(models) => {
                if let Some(Bottom::Model(popup)) = &mut self.bottom {
                    popup.replace_models(models);
                    self.scheduler.request();
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => self.model_discovery = Some(rx),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {}
        }
    }

    pub(crate) fn step_effort(&mut self, up: bool) {
        let current = &self.selection;
        match step_effort(&current.model, current.effort, up) {
            Some(next) => self.select(self.selection.model.clone(), next),
            None => {
                let text = up
                    .then(|| advanced_hint(&current.model))
                    .flatten()
                    .unwrap_or_else(|| {
                        let bound = if up { "highest" } else { "lowest" };
                        format!(
                            "reasoning is already at the {bound} level ({})",
                            current.effort
                        )
                    });
                self.notice(text);
            }
        }
    }

    pub(crate) fn cycle_model(&mut self, forward: bool) {
        match self.selection.next_model(forward) {
            Some(model) => {
                let effort = model.clamp_effort(self.selection.effort);
                self.select(model, effort);
            }
            None => self.notice("only one model used this session - /model picks another"),
        }
    }

    pub(crate) fn select(&mut self, model: Model, effort: Effort) {
        let changed = selector(&model) != selector(&self.selection.model);
        if changed {
            remember(&selector(&model));
        }
        self.selection.select(model, effort);
        self.scheduler.request();
    }

    pub fn notice(&mut self, text: impl Into<String>) {
        self.commit_cell(&Cell::Notice { text: text.into() });
        self.scheduler.request();
    }

    pub fn advisory(&mut self, source: &str, text: impl Into<String>) {
        self.commit_cell(&Cell::Advisory {
            source: source.to_owned(),
            text: text.into(),
        });
        self.scheduler.request();
    }
}
