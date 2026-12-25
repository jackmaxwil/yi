//! What the model reads at `debug://`: the paused program as text. Nothing here asks the debugger
//! for more than a variable's children, so nothing the model does runs, steps or changes it.

use yi_types::debug::{DebugAsk, DebugState, DebugStatus, DebugView, more};

use super::Debug;

/// The longest a page waits for the debugger to finish answering for a stop.
const SETTLE: std::time::Duration = std::time::Duration::from_secs(5);

/// Lines of the program's output a page ends with.
const TAIL: usize = 50;

impl Debug {
    fn settled(&self) -> Result<DebugView, String> {
        let until = std::time::Instant::now().checked_add(SETTLE);
        loop {
            let mut view = DebugView::default();
            view.take(self.ask(DebugAsk::Look)?);
            let waits =
                view.state.loading && until.is_some_and(|until| std::time::Instant::now() < until);
            if !waits {
                return Ok(view);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    /// The whole debugger, or with `id` one variable and its children. `more/frames` and
    /// `more/variables` bring the next page of a cut list first, and `more/output` every line kept.
    pub fn page(&self, id: &str) -> Result<String, String> {
        match id {
            "more/frames" => _ = self.ask(DebugAsk::Frames)?,
            "more/variables" => _ = self.ask(DebugAsk::Expand { id: String::new() })?,
            _ => {}
        }
        let view = self.settled()?;
        if matches!(id, "" | "more/frames" | "more/variables" | "more/output") {
            return Ok(whole(&view, id == "more/output"));
        }
        let find = |view: &DebugView| view.state.variables.iter().find(|v| v.id == id).cloned();
        let gone =
            || format!("no variable {id} in the paused frame; read debug:// for those it has");
        let held = find(&view).ok_or_else(gone)?;
        let shows = |view: &DebugView| {
            let under = |v: &&yi_types::debug::DebugVariable| v.parent.as_deref() == Some(id);
            view.state.variables.iter().filter(under).count()
        };
        let mut view = view;
        if held.expandable && (shows(&view) == 0 || held.total.is_some()) {
            self.ask(DebugAsk::Expand { id: id.to_owned() })?;
            view = self.settled()?;
        }
        let held = find(&view).ok_or_else(gone)?;
        let under: Vec<_> = (view.state.variables.iter())
            .filter(|v| v.id == id || v.id.starts_with(&format!("{id}.")))
            .cloned()
            .collect();
        let mut rows = vec![variables(&under)];
        let next = format!("read debug://{id} again for the next");
        rows.extend(more(shows(&view), held.total, "children", &next));
        Ok(rows.join("\n"))
    }
}

fn variables(held: &[yi_types::debug::DebugVariable]) -> String {
    let rows = held.iter().map(|v| {
        let kind = match v.kind.as_str() {
            "" => String::new(),
            kind => format!(": {kind}"),
        };
        let was = v
            .was
            .as_ref()
            .map(|was| format!(" (was {was})"))
            .unwrap_or_default();
        let opens = if v.expandable { " …" } else { "" };
        format!("{}{kind} = {}{was}{opens}", v.id, v.value)
    });
    rows.collect::<Vec<_>>().join("\n")
}

fn heading(state: &DebugState) -> String {
    let mut words = vec![state.status.word().to_owned()];
    if !state.program.is_empty() {
        words.push(state.program.clone());
    }
    if !state.reason.is_empty() {
        words.push(state.reason.clone());
    }
    words.join(" · ")
}

fn whole(view: &DebugView, output: bool) -> String {
    let state = &view.state;
    let mut rows = vec![heading(state)];
    if state.threads.len() > 1 {
        rows.push("\nthreads".to_owned());
        rows.extend(state.threads.iter().map(|thread| {
            let shown = if state.thread.as_ref() == Some(&thread.id) {
                " (shown)"
            } else {
                ""
            };
            format!("{}{shown}", thread.name)
        }));
    }
    if state.status == DebugStatus::Paused {
        rows.push("\nframes".to_owned());
        rows.extend(state.frames.iter().enumerate().map(|(n, frame)| {
            let shown = if n == state.frame { " (shown)" } else { "" };
            let at = frame
                .path
                .as_deref()
                .map_or_else(String::new, |path| format!(" {path}:{}", frame.line));
            format!("#{n} {}{at}{shown}", frame.name)
        }));
        let next = "read debug://more/frames for the next";
        rows.extend(more(state.frames.len(), state.frames_total, "frames", next));
        rows.push(
            "\nvariables (read debug://NAME for the children of one that ends in …)".to_owned(),
        );
        rows.push(variables(&state.variables));
        let own = state
            .variables
            .iter()
            .filter(|v| v.parent.is_none())
            .count();
        let next = "read debug://more/variables for the next";
        rows.extend(more(own, state.variables_total, "variables", next));
    }
    if !state.watches.is_empty() {
        rows.push("\nwatches".to_owned());
        rows.extend(
            (state.watches.iter()).map(|watch| format!("{} = {}", watch.expression, watch.value)),
        );
    }
    if !state.breakpoints.is_empty() {
        rows.push("\nbreakpoints".to_owned());
        rows.extend(state.breakpoints.iter().map(|mark| {
            let only = mark.condition.as_ref().map(|only| format!(" when {only}"));
            let log = mark.log.as_ref().map(|log| format!(" logs {log}"));
            let off = if mark.off { " (off)" } else { "" };
            format!(
                "{}:{}{}{}{off}",
                mark.path,
                mark.line,
                only.unwrap_or_default(),
                log.unwrap_or_default()
            )
        }));
    }
    if view.lines().len() > 0 {
        rows.push("\noutput".to_owned());
        let kept = view.lines().len();
        let skip = if output { 0 } else { kept.saturating_sub(TAIL) };
        match skip {
            0 => rows.extend(view.cut()),
            _ => rows.push(format!(
                "[… newest {TAIL} of {kept} lines (TAIL {TAIL}); read debug://more/output for every line kept]"
            )),
        }
        rows.extend(view.lines().skip(skip).map(|line| line.text.clone()));
    }
    rows.join("\n")
}
