//! What the model reads at `debug://`: what a person's debugger shows, as text. It asks the program
//! for nothing: a variable nobody opened is not opened here, since reading one can run its code.

use std::collections::HashSet;

use yi_types::debug::{
    DebugAsk, DebugState, DebugStatus, DebugVariable, DebugView, DebugWatch, more,
};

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
        // A value hidden for its name's sake may stand alone in the output, where it has none.
        let named = view.state.variables.iter();
        let named = named.map(|v| (row(v), &v.id, &v.value));
        let watches = view.state.watches.iter();
        let watches = watches.map(|w| (watched(w), &w.expression, &w.value));
        let (mut text, mut open, mut alone) = (text, HashSet::new(), Vec::new());
        for (row, name, value) in named.chain(watches) {
            let secrets = secrets(name, value);
            if secrets.is_empty() {
                open.insert(row);
                continue;
            }
            let mut own = row.clone();
            for hit in yi_tools::quoted_secrets(&row).into_iter().rev() {
                own.replace_range(hit, HIDDEN);
            }
            text = text.replace(&row, &own);
            alone.extend(secrets.into_iter().filter(|s| s.chars().count() >= ALONE));
        }
        // Only now: a row is found by all of its text, another's secret in it too.
        for secret in alone {
            text = text.replace(&secret, HIDDEN);
        }
        let mut clean = Vec::new();
        redactor.push(text.as_bytes(), &mut clean);
        redactor.finish(&mut clean);
        let clean = String::from_utf8_lossy(&clean);
        // A pointer and a number are no secret, whatever the variable that holds one is called.
        let rows = text.lines().zip(clean.lines()).map(|(was, clean)| {
            let known = open.contains(was.strip_suffix(CLOSED).unwrap_or(was));
            if known { was } else { clean }
        });
        Ok(rows.collect::<Vec<_>>().join("\n"))
    }
}

const HIDDEN: &str = "[redacted]";
/// The characters a secret needs to be hidden where no name is beside it: a shorter one is a word
/// the output has for other reasons.
const ALONE: usize = 6;

/// What stands after the row of a variable nobody opened.
const CLOSED: &str = " …";

/// The secrets in `value` once `name` is before it: not the pointer a string of C comes with, and
/// not a number.
fn secrets(name: &str, value: &str) -> Vec<String> {
    let pointer = value.strip_prefix("0x");
    let value = pointer.map_or(value, |at| at.split_once(' ').map_or("", |(_, past)| past));
    // A string of bytes has a letter before its quote.
    let quote = value.find(['"', '\'']).filter(|at| *at == 1);
    let value = value.get(quote.unwrap_or(0)..).unwrap_or_default();
    if value.parse::<f64>().is_ok() {
        return Vec::new();
    }
    let said = format!("{name} = {value}");
    let secret = |hit: yi_tools::SecretHit| {
        let held = said.get(hit.start..hit.end)?;
        // As the redactor has it: a word with no digit is a name more often than a secret.
        let word = hit.kind == "assigned-secret" && !held.bytes().any(|b| b.is_ascii_digit());
        (!word).then(|| held.to_owned())
    };
    let quoted = yi_tools::quoted_secrets(&said).into_iter();
    let quoted = quoted.filter_map(|hit| said.get(hit).map(str::to_owned));
    let hits = yi_tools::find_secrets(&said);
    let hits = hits.into_iter().filter_map(secret);
    hits.chain(quoted).collect()
}

/// The value right after the name, which is how a secret is known by its name.
fn row(v: &DebugVariable) -> String {
    let kind = match v.kind.as_str() {
        "" => String::new(),
        kind => format!(" ({kind})"),
    };
    format!("{} = {}{kind}", v.id, v.value)
}

fn watched(watch: &DebugWatch) -> String {
    format!("{} = {}", watch.expression, watch.value)
}

/// A row for each variable, and one for what nobody has read of them yet.
fn variables(held: &[DebugVariable]) -> Vec<String> {
    let shown = |id: &str| {
        let under = held.iter().filter(|v| v.parent.as_deref() == Some(id));
        under.count()
    };
    let (mut rows, mut cut, mut closed) = (Vec::new(), Vec::new(), 0_usize);
    for v in held {
        let shut = v.expandable && shown(&v.id) == 0;
        closed = closed.saturating_add(usize::from(shut));
        rows.push(format!("{}{}", row(v), if shut { CLOSED } else { "" }));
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
    }
    if state.status == DebugStatus::Paused {
        rows.push("\nframes".to_owned());
        rows.extend(state.frames.iter().enumerate().map(|(n, frame)| {
            let shown = if n == state.frame { " (shown)" } else { "" };
            let line = frame.place().map(|(_, line)| format!(":{line}"));
            let path = frame.path.as_ref().map(|path| format!(" {path}"));
            let why = frame.unbound.as_ref().filter(|_| n == state.frame);
            let at =
                [path, line, why.map(|why| format!(" ({why})"))].map(Option::unwrap_or_default);
            format!("#{n} {}{}{shown}", frame.name, at.concat())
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
        rows.extend(state.watches.iter().map(watched));
    }
    if !state.breakpoints.is_empty() {
        rows.push("\nbreakpoints".to_owned());
        rows.extend(state.breakpoints.iter().map(|mark| {
            let only = mark.condition.as_ref().map(|only| format!(" when {only}"));
            let log = mark.log.as_ref().map(|log| format!(" logs {log}"));
            let off = if mark.off { " (off)" } else { "" };
            let why = mark.unbound.as_ref().map(|why| format!(" ({why})"));
            format!(
                "{}:{}{}{}{off}{}",
                mark.path,
                mark.line,
                only.unwrap_or_default(),
                log.unwrap_or_default(),
                why.unwrap_or_default()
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
