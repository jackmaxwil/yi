//! Subscription quota in the solo TUI: the status row's one-number gauge, and the `/quota` page.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;
use yi_runtime::quota::{Group, Quota, Window};
use yi_runtime::quota_view::Section;

use crate::colors::Theme;
use crate::keymap::{KeyCodeValue, SingleKey};
use crate::popup::{BottomView, PopupResult, clip};

const REFETCH: Duration = Duration::from_secs(120);
const SETTLE: Duration = Duration::from_secs(10);
const WARN: f64 = 0.7;
const ALARM: f64 = 0.9;
const NARROW: usize = 96;

/// The session provider's quota, read off the render thread. A turn's end marks it stale, but a
/// read never repeats inside `SETTLE`, so a burst of short turns costs one request.
#[derive(Default)]
pub struct Gauge {
    state: Mutex<GaugeState>,
    changed: AtomicBool,
}

#[derive(Default)]
struct GaugeState {
    provider: String,
    quota: Option<Quota>,
    fetched: Option<Instant>,
    fetching: bool,
    stale: bool,
}

impl Gauge {
    fn lock(&self) -> MutexGuard<'_, GaugeState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn invalidate(&self) {
        self.lock().stale = true;
    }

    pub fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::Relaxed)
    }

    /// `None` for a provider with no quota source or no reading yet; the read it starts lands
    /// on a later frame.
    pub fn reading(self: &Arc<Self>, provider: &str) -> Option<Quota> {
        if !yi_runtime::quota::supports(provider) {
            return None;
        }
        let mut state = self.lock();
        if state.provider != provider {
            *state = GaugeState {
                provider: provider.to_owned(),
                ..GaugeState::default()
            };
        }
        let due = !state.fetching
            && state.fetched.is_none_or(|at| {
                let age = at.elapsed();
                age >= REFETCH || (state.stale && age >= SETTLE)
            });
        let held = state.quota.clone();
        if due {
            state.fetching = true;
        }
        drop(state);
        if due {
            let cell = Arc::clone(self);
            let provider = provider.to_owned();
            let asking = std::thread::Builder::new().spawn(move || {
                let result = yi_runtime::quota_view::gauge(&provider);
                let mut state = cell.lock();
                state.fetching = false;
                if state.provider == provider {
                    state.fetched = Some(Instant::now());
                    state.stale = false;
                    state.quota = result.ok();
                }
                drop(state);
                cell.changed.store(true, Ordering::Relaxed);
            });
            if asking.is_err() {
                self.lock().fetching = false;
            }
        }
        held
    }
}

/// `5h 6%`: the window that will stop this model first, and how full it is.
pub fn segment(quota: &Quota, model_name: &str) -> Option<(String, f64)> {
    let window = quota.binding(model_name)?;
    Some((
        format!(
            "{} {}",
            window.short,
            yi_runtime::quota::percent(window.used)
        ),
        window.used,
    ))
}

type Slot = Arc<Mutex<Option<Result<Vec<Section>, String>>>>;

pub struct QuotaPage {
    current: String,
    args: String,
    sections: Vec<Section>,
    error: Option<String>,
    busy: Option<Slot>,
}

impl QuotaPage {
    pub fn open(current: &str, args: &str) -> Self {
        let mut page = Self::ready(current, args, Vec::new());
        match yi_runtime::quota_view::wanted(current, args) {
            Ok(_) => page.fetch(),
            Err(error) => page.error = Some(error),
        }
        page
    }

    pub fn ready(current: &str, args: &str, sections: Vec<Section>) -> Self {
        Self {
            current: current.to_owned(),
            args: args.to_owned(),
            sections,
            error: None,
            busy: None,
        }
    }

    fn fetch(&mut self) {
        let slot: Slot = Arc::new(Mutex::new(None));
        let writer = Arc::clone(&slot);
        let (current, args) = (self.current.clone(), self.args.clone());
        let asking = std::thread::Builder::new().spawn(move || {
            let outcome = yi_runtime::quota_view::collect(&current, &args);
            if let Ok(mut guard) = writer.lock() {
                *guard = Some(outcome);
            }
        });
        if let Err(error) = asking {
            self.error = Some(error.to_string());
            return;
        }
        self.error = None;
        self.busy = Some(slot);
    }

    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    pub fn poll(&mut self) -> bool {
        let Some(slot) = &self.busy else {
            return false;
        };
        let Some(outcome) = slot.lock().ok().and_then(|mut guard| guard.take()) else {
            return false;
        };
        self.busy = None;
        match outcome {
            Ok(sections) => self.sections = sections,
            Err(error) => self.error = Some(error),
        }
        true
    }

    fn header(&self, theme: &Theme) -> Line<'static> {
        let mut spans = vec![Span::styled(
            " Quota ".to_owned(),
            theme.accent_style().add_modifier(Modifier::BOLD),
        )];
        let what = match self.args.trim() {
            "" => self.current.clone(),
            other => other.to_owned(),
        };
        spans.push(Span::styled(what, theme.muted_style()));
        if self.busy.is_some() {
            spans.push(Span::styled(
                " · fetching…".to_owned(),
                theme.accent_style(),
            ));
        }
        Line::from(spans)
    }
}

fn level_style(used: f64, theme: &Theme) -> Style {
    let color = if used >= ALARM {
        theme.error
    } else if used >= WARN {
        theme.warning
    } else {
        theme.success
    };
    Style::default().fg(color)
}

fn window_lines(window: &Window, width: usize, now_ms: u64, theme: &Theme) -> Vec<Line<'static>> {
    let cells = if width >= NARROW { 20 } else { 10 };
    let level = level_style(window.used, theme);
    let percent = format!(" {:>4} used", yi_runtime::quota::percent(window.used));
    let mut spans = vec![
        Span::styled(
            format!("   {:<13}", clip(&window.label, 12)),
            theme.muted_style(),
        ),
        Span::styled(yi_runtime::quota::bar_of(window.used, cells), level),
        Span::styled(percent.clone(), level),
    ];
    let mut out = Vec::new();
    if let Some(iso) = &window.reset {
        let tail = format!("resets {}", yi_runtime::schedule::reset_label(iso, now_ms));
        let used = 3 + 13 + cells + UnicodeWidthStr::width(percent.as_str());
        if used + 2 + UnicodeWidthStr::width(tail.as_str()) <= width {
            spans.push(Span::styled(format!("  {tail}"), theme.dim_style()));
            out.push(Line::from(spans));
        } else {
            out.push(Line::from(spans));
            out.push(Line::from(Span::styled(
                format!("     {}", clip(&tail, width.saturating_sub(5))),
                theme.dim_style(),
            )));
        }
    } else {
        out.push(Line::from(spans));
    }
    out
}

fn group_lines(group: &Group, width: usize, now_ms: u64, theme: &Theme) -> Vec<Line<'static>> {
    let mut out = vec![Line::from(Span::styled(
        format!("  {}", group.name),
        theme.muted_style().add_modifier(Modifier::BOLD),
    ))];
    if let Some(models) = &group.models {
        out.push(Line::from(Span::styled(
            format!("  {}", clip(models, width.saturating_sub(2))),
            theme.dim_style(),
        )));
    }
    for window in &group.windows {
        out.extend(window_lines(window, width, now_ms, theme));
    }
    out
}

fn section_lines(
    (provider, result): &Section,
    width: usize,
    now_ms: u64,
    theme: &Theme,
) -> Vec<Line<'static>> {
    let mut title = vec![Span::styled(
        format!(" {provider}"),
        theme.accent_style().add_modifier(Modifier::BOLD),
    )];
    let quota = match result {
        Ok(quota) => quota,
        Err(error) => {
            return vec![
                Line::from(title),
                Line::from(Span::styled(
                    format!(
                        "  ✕ {}",
                        clip(&crate::popup::one_line(error), width.saturating_sub(4))
                    ),
                    Style::default().fg(theme.error),
                )),
            ];
        }
    };
    let detail: String = [&quota.plan, &quota.project]
        .into_iter()
        .flatten()
        .map(|part| format!(" · {part}"))
        .collect();
    let room = width.saturating_sub(UnicodeWidthStr::width(provider.as_str()) + 1);
    title.push(Span::styled(clip(&detail, room), theme.muted_style()));
    let mut out = vec![Line::from(title)];
    for group in &quota.groups {
        out.extend(group_lines(group, width, now_ms, theme));
    }
    if let Some(note) = &quota.note {
        let line = Line::from(Span::styled(format!("  {note}"), theme.dim_style()));
        out.extend(crate::wrap::wrap_line(&line, width, "  "));
    }
    out
}

impl BottomView for QuotaPage {
    fn lines(&self, width: usize, theme: &Theme) -> Vec<Line<'static>> {
        let now_ms = yi_runtime::session_store::now_ms();
        let mut out = vec![self.header(theme)];
        if let Some(error) = &self.error {
            out.push(Line::from(Span::styled(
                format!(
                    " ✕ {}",
                    clip(&crate::popup::one_line(error), width.saturating_sub(4))
                ),
                Style::default().fg(theme.error),
            )));
        }
        for (index, section) in self.sections.iter().enumerate() {
            if index > 0 {
                out.push(Line::default());
            }
            out.extend(section_lines(section, width, now_ms, theme));
        }
        out.push(Line::from(Span::styled(
            " r refresh · esc close".to_owned(),
            theme.dim_style(),
        )));
        out
    }

    fn handle_key(&mut self, key: &SingleKey) -> PopupResult {
        match key.code {
            KeyCodeValue::Esc => return PopupResult::Close,
            KeyCodeValue::Char('r') if self.busy.is_none() => self.fetch(),
            _ => {}
        }
        PopupResult::Open
    }
}

impl crate::app::App {
    pub fn open_quota(&mut self, args: &str) {
        let current = self.selection.model.provider.clone();
        self.bottom = Some(crate::app::Bottom::Quota(Box::new(QuotaPage::open(
            &current, args,
        ))));
        self.scheduler.request();
    }

    pub(crate) fn poll_quota(&mut self) {
        let page = match &mut self.bottom {
            Some(crate::app::Bottom::Quota(page)) => page.poll(),
            _ => false,
        };
        if page || self.gauge.take_changed() {
            self.scheduler.request();
        }
    }
}
