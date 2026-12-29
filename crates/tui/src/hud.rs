use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use yi_types::todo::TodoList;

use crate::colors::Theme;

#[derive(Debug, Clone, Default)]
pub struct HudInput {
    pub goal: Option<GoalView>,
    pub landing: Option<String>,
    pub plan: Option<PlanProgress>,
    pub todos: Option<TodoList>,
    pub refusal: Option<yi_types::plan_row::Change>,
    pub spec: Option<yi_types::spec_row::SpecCall>,
    pub width: usize,
    pub live: bool,
    pub steering: Vec<String>,
    pub memory: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanProgress {
    pub done: usize,
    pub total: usize,
    pub running: Option<String>,
}

impl PlanProgress {
    pub fn line(&self, live: bool) -> String {
        let mut line = format!("Plan {}/{}", self.done, self.total);
        if let Some(running) = &self.running {
            let at = if live { "now" } else { "paused" };
            line.push_str(&format!(" · {at}: {running}"));
        }
        line
    }
}

#[derive(Debug, Clone)]
pub struct GoalView {
    pub objective: String,
    pub status: String,
    pub tokens_used: u64,
    pub token_budget: Option<u64>,
}

pub(crate) fn input(
    app: &crate::app::App,
    goal: Option<GoalView>,
    memory: Option<String>,
) -> HudInput {
    HudInput {
        goal,
        landing: app.landing.as_ref().map(yi_runtime::slash::landing_line),
        plan: app.plan_progress.clone(),
        todos: app.todos.clone(),
        refusal: app.plan_rows.refusal.clone(),
        spec: app.plan_rows.spec.clone(),
        width: app.width,
        live: app.running,
        steering: app.steering.clone(),
        memory,
    }
}

/// The goal header over the plan panel and the indented landing, memory and steering rows.
pub fn render(input: &HudInput, theme: &Theme) -> Vec<Line<'static>> {
    let mut content: Vec<Line<'static>> = Vec::new();
    let header = match &input.goal {
        Some(goal) => {
            let mut header = format!("Goal {}", goal.objective);
            header.push_str(&format!(" · {}", goal.status));
            if let Some(budget) = goal.token_budget {
                header.push_str(&format!(
                    " · {}k/{}k",
                    goal.tokens_used / 1000,
                    budget / 1000
                ));
            }
            Some(header)
        }
        None => None,
    };
    let panel = (input.todos.as_ref())
        .map(|list| crate::planpanel::lines(list, input.refusal.as_ref(), input.width, theme))
        .unwrap_or_default();
    let plan = input.plan.as_ref().filter(|_| panel.is_empty());
    let header = match (header, plan) {
        (None, Some(plan)) => Some(plan.line(input.live)),
        (Some(header), Some(plan)) => {
            content.push(Line::from(Span::styled(
                plan.line(input.live),
                theme.muted_style(),
            )));
            Some(header)
        }
        (header, None) => header,
    };
    for (label, value) in [("Land", &input.landing), ("Memory", &input.memory)] {
        if let Some(value) = value {
            content.push(Line::from(Span::styled(
                format!("{label} · {value}"),
                theme.muted_style(),
            )));
        }
    }
    if !input.steering.is_empty() {
        content.push(Line::from(Span::styled(
            format!(
                "{} · {}",
                if input.live { "Steering" } else { "Queued" },
                input.steering.len()
            ),
            theme.muted_style(),
        )));
        for (i, item) in input.steering.iter().enumerate() {
            let flat = item.replace('\n', " ↵ ");
            let mut flat = flat.trim().to_owned();
            if flat.chars().count() > 60 {
                flat = flat.chars().take(60).collect::<String>() + "…";
            }
            content.push(Line::from(Span::styled(
                format!("  {}. {flat}", i + 1),
                theme.dim_style(),
            )));
        }
    }

    let spec = (input.spec.as_ref())
        .map(|call| crate::specrow::pinned(call, input.width, theme))
        .unwrap_or_default();
    if content.is_empty() && header.is_none() && panel.is_empty() && spec.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    if let Some(header) = header {
        out.push(Line::from(Span::styled(
            format!(" {header}"),
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD),
        )));
    }
    out.extend(spec);
    out.extend(panel);
    for line in content {
        let mut spans = vec![Span::raw("   ")];
        spans.extend(line.spans);
        out.push(Line::from(spans));
    }
    out
}
