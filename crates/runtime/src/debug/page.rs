//! What the model reads at `debug://`: what a person's debugger shows, as text. It asks the program
//! for nothing: a variable nobody opened is not opened here, since reading one can run its code.

use yi_types::debug::{DebugAsk, DebugState, DebugStatus, DebugVariable, DebugView, more};

use super::Debug;

/// What brings a list's next page, which only a person does.
const NEXT: &str = "the user can bring more in the debugger of their app";

impl Debug {
    /// The whole debugger, or with `id` one variable and what a person opened under it.
    pub fn page(&self, id: &str) -> Result<String, String> {
        let mut view = DebugView::default();
        view.take(self.ask(DebugAsk::Look)?);
        let text = if id.is_empty() {
            whole(&view)
        } else {
            let held = &view.state.variables;
            let under = format!("{id}.");
            let under = held
                .iter()
                .filter(|v| v.id == id || v.id.starts_with(&under));
            let under: Vec<_> = under.cloned().collect();
            if !under.iter().any(|v| v.id == id) {
                return Err(format!(
                    "no variable {id} in the paused frame; read debug:// for those it has"
                ));
            }
            variables(&under).join("\n")
        };
        let mut redactor =
            yi_tools::Redactor::new().ok_or("not shown: what hides its secrets could not build")?;
        let mut clean = Vec::new();
        redactor.push(text.as_bytes(), &mut clean);
        redactor.finish(&mut clean);
        let clean = String::from_utf8_lossy(&clean).into_owned();
        // A value hidden for its name's sake may stand alone in the output, where it has none.
        let named = view.state.variables.iter().map(|v| (&v.id, &v.value));
        let named = named.chain(view.state.watches.iter().map(|w| (&w.expression, &w.value)));
        Ok(named.fold(clean, |clean, (name, value)| {
            let hidden = text.contains(&format!("{name} = {value}"))
                && !clean.contains(&format!("{name} = {value}"));
            match hidden {
                true => clean.replace(value.as_str(), "[redacted]"),
                false => clean,
            }
        }))
    }
}

/// A row for each variable, and one for what nobody has read of them yet.
fn variables(held: &[DebugVariable]) -> Vec<String> {
    let shown = |id: &str| {
        let under = held.iter().filter(|v| v.parent.as_deref() == Some(id));
        under.count()
    };
    let (mut rows, mut cut, mut closed) = (Vec::new(), Vec::new(), 0_usize);
    for v in held {
        let kind = match v.kind.as_str() {
            "" => String::new(),
            kind => format!(" ({kind})"),
        };
        let shut = v.expandable && shown(&v.id) == 0;
        closed = closed.saturating_add(usize::from(shut));
        let opens = if shut { " …" } else { "" };
        // The value right after the name, which is how a secret is known by its name.
        rows.push(format!("{} = {}{kind}{opens}", v.id, v.value));
        let children = format!("children of {}", v.id);
        cut.extend(more(shown(&v.id), v.total, &children, NEXT));
    }
    rows.extend(cut);
    if closed > 0 {
        rows.push(format!(
            "[… {closed} of {} variables end in … and are closed; the user can open one in the debugger of their app]",
            held.len()
        ));
    }
    rows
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

fn whole(view: &DebugView) -> String {
    let state = &view.state;
    let mut rows = vec![heading(state)];
    if state.loading {
        rows.push("[… the debugger is still reading this stop; read debug:// again]".to_owned());
    }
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
        let total = state.threads_total;
        rows.extend(more(state.threads.len(), total, "threads", NEXT));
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
        rows.extend(more(state.frames.len(), state.frames_total, "frames", NEXT));
        rows.push("\nvariables".to_owned());
        rows.extend(variables(&state.variables));
        let own = state
            .variables
            .iter()
            .filter(|v| v.parent.is_none())
            .count();
        rows.extend(more(own, state.variables_total, "variables", NEXT));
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
        rows.extend(view.cut());
        rows.extend(view.lines().map(|line| line.text.clone()));
    }
    rows.join("\n")
}
