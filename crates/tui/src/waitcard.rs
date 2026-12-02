//! The wait card: a job's start, the wait on it and its result as one subject between two rules.

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use crate::cell::{Cell, ToolCell, ToolStatus, TranscriptMode, elapsed_label};
use crate::colors::Theme;
use crate::history::History;
use yi_types::job::{Standing, Times};
use yi_types::schedule::{WatcherJob, WatcherTrigger};

const INDENT: &str = "   ";
const BAR: usize = 44;
const SHORT_BAR: usize = 20;
/// The name a watcher's wake card goes by among tool cells; no tool is called this.
const WATCH: &str = "watch";
const WAIT: &str = "wait";

/// The card's one coloured tone, by how the job stands.
fn hue(standing: Standing, theme: &Theme) -> Color {
    match standing {
        Standing::Waiting | Standing::Background | Standing::Running => theme.blue5,
        Standing::Exited(0) => theme.success,
        Standing::Exited(_) | Standing::Killed => theme.error,
        Standing::Stopped => theme.warning,
    }
}

/// A `bash` call with no command and a `wait` on a job are about a job: the call keeps what it
/// asked and that job's command, from the card of the call that became it.
pub(crate) fn called(history: &History, tool: &str, args: &Value) -> Value {
    let mut source = crate::transcript::card_source(args);
    let named = args.get("command").is_some_and(Value::is_string);
    let on = args
        .get("on")
        .and_then(Value::as_str)
        .filter(|_| tool == WAIT);
    let numbered = on.and_then(|on| on.strip_prefix("job://")?.parse::<u64>().ok());
    let about_job = match on {
        Some(on) => on == "job" || numbered.is_some(),
        None => tool == "bash" && !named,
    };
    let Some(kept) = source.as_object_mut() else {
        return source;
    };
    kept.extend(on.map(|on| ("on".to_owned(), json!(on))));
    for (key, as_key) in [
        ("job", "job"),
        ("wait", "wait"),
        ("kill", "kill"),
        ("hold", "wait"),
    ] {
        kept.extend(
            args.get(key)
                .map(|asked| (as_key.to_owned(), asked.clone())),
        );
    }
    if about_job {
        kept.insert("jobCall".to_owned(), Value::Bool(true));
        let job = numbered.or_else(|| args.get("job").and_then(Value::as_u64));
        if let Some((job, command)) = history.job_started(job) {
            kept.insert("job".to_owned(), json!(job));
            kept.insert("jobCommand".to_owned(), json!(command));
        }
    }
    source
}

/// A job's result that reached the session on its own is that job's card, not a note of markup.
pub(crate) fn arrival(history: &History, text: &str) -> Option<Cell> {
    let (job, code, times, body) = yi_types::job::arrival(text)?;
    let ms = |read: fn(Times) -> u64| times.map(read);
    let status = match code {
        0 => ToolStatus::Done,
        _ => ToolStatus::Failed,
    };
    Some(Cell::Tool(ToolCell {
        name: "bash".to_owned(),
        call_id: String::new(),
        status,
        summary: String::new(),
        digest: None,
        preview: crate::transcript::preview_lines(body, 80, 40),
        elapsed_ms: 0,
        calls: 1,
        details: json!({
            "job": job, "exitCode": code, "arrived": true,
            "jobCommand": history.job_started(Some(job)).map(|(_, command)| command),
            "ranMs": ms(|times| times.ran), "afterMs": ms(|times| times.after),
            "timeoutSecs": ms(|times| times.limit / 1000),
        }),
    }))
}

/// `10m` for a round limit, where [`elapsed_label`] would say `10m 0s`.
fn round_label(ms: u64) -> String {
    match ms {
        0 => "0s".to_owned(),
        ms if ms % 60_000 == 0 => format!("{}m", ms / 60_000),
        ms => elapsed_label(ms),
    }
}

/// A measure of `done` in `total` with a bead where something changed; past `total` reads full.
fn bar(
    done: u64,
    total: u64,
    beads: &[u64],
    cells: usize,
    hue: Color,
    theme: &Theme,
) -> Vec<Span<'static>> {
    let wide = u64::try_from(cells).unwrap_or(u64::MAX);
    let cell = |at: u64| {
        let at = at.min(total).saturating_mul(wide).checked_div(total);
        usize::try_from(at.unwrap_or(0)).unwrap_or(cells)
    };
    let last = cells.saturating_sub(1);
    let beads: Vec<usize> = beads.iter().map(|at| cell(*at).min(last)).collect();
    Vec::from(crate::agents::fill_track(
        cells,
        cell(done),
        (&beads, '●'),
        ('━', '─'),
        (Style::default().fg(hue), theme.dim_style()),
    ))
}

/// The job's result rows: its headline, which the title already says, and the paragraph
/// written to the model about a job it now has, are not output.
fn output(cell: &ToolCell, standing: Standing, command: Option<&str>) -> Vec<String> {
    let rows = cell.preview.iter();
    let skip = match standing {
        Standing::Waiting => return Vec::new(),
        Standing::Background => {
            let told = |row: &&String| !row.starts_with("[still running after ");
            return rows.filter(told).cloned().collect();
        }
        // The headline carries the whole command, one row for each of its lines; the caller
        // has matched `command` to it as the preview redraws it, tabs and all.
        _ => command.map_or(1, |command| command.split('\n').count()),
    };
    let told = |row: &&String| !row.starts_with("[End the turn: ");
    rows.skip(skip).filter(told).cloned().collect()
}

fn plural(count: usize, noun: &str) -> String {
    match count {
        1 => noun.to_owned(),
        _ => format!("{noun}s"),
    }
}

fn count(details: &Value, key: &str) -> Option<u64> {
    details.get(key).and_then(Value::as_u64)
}

/// The rows of a cell that draws itself in place of the tool card: a notebook cell, or a call
/// about a job.
pub(crate) fn own(
    cell: &ToolCell,
    width: usize,
    theme: &Theme,
    mode: TranscriptMode,
    spinner_phase: usize,
) -> Option<Vec<Line<'static>>> {
    match cell.name.as_str() {
        "ipython" => Some(crate::pycell::lines(
            cell,
            width,
            theme,
            mode,
            spinner_phase,
        )),
        _ => lines(cell, cell.elapsed_ms, width, theme, mode),
    }
}

/// A job call's card, or nothing for any other call: `elapsed` is the call's own time so far.
pub(crate) fn lines(
    cell: &ToolCell,
    elapsed: u64,
    width: usize,
    theme: &Theme,
    mode: TranscriptMode,
) -> Option<Vec<Line<'static>>> {
    let details = &cell.details;
    let flag = |key: &str| details.get(key).and_then(Value::as_bool) == Some(true);
    if cell.name == WATCH || (cell.name == WAIT && !flag("jobCall")) {
        return other(cell, elapsed, width, theme, mode);
    }
    let (became, live) = (flag("backgrounded"), cell.status == ToolStatus::Running);
    let ours = matches!(cell.name.as_str(), "bash" | WAIT);
    if !ours || !(became || flag("jobCall") || flag("arrived")) {
        return None;
    }
    let headline = cell.preview.first().map_or("", String::as_str);
    let standing = Standing::of(details, details, live, headline)?;
    let known = ["command", "jobCommand"]
        .into_iter()
        .find_map(|key| details.get(key).and_then(Value::as_str));
    let said = yi_types::job::said(headline).filter(|_| !became && !live);
    // Incident: job numbers start again in a new process, so the card found by number may be
    // an older job's; a result's own headline decides, read as the preview redraws it.
    let first = |command: &str| crate::transcript::show_controls(command.lines().next()?).into();
    let ours = |command: &&str| {
        let first: Option<String> = first(command);
        said.is_none() || first.is_some_and(|first| headline.ends_with(&first))
    };
    let known = known.filter(ours);
    let command = known.or(said).unwrap_or("");
    let command = command.split_whitespace().collect::<Vec<_>>().join(" ");
    let job = count(details, "job").map(|job| format!("job {job}"));
    let (mark, hue) = (standing.mark(), hue(standing, theme));
    // A wait that ended its turn left the job running on purpose: it waits, it did not run out.
    let word = match flag("detached") {
        true => "waiting".to_owned(),
        false => standing.word(),
    };
    let (grey, tone) = (theme.quiet_style(), Style::default().fg(hue));
    let strong = tone.add_modifier(Modifier::BOLD);
    let elapsed = match elapsed {
        0 => count(details, "durationMs").unwrap_or(0),
        elapsed => elapsed,
    };
    let asked = yi_types::job::asked_ms(details);
    let mut right = Vec::new();
    if let Some(job) = job.as_deref().filter(|_| !command.is_empty()) {
        right.push(Span::styled(format!("{job} · "), grey));
    }
    match (standing, asked) {
        (Standing::Waiting, Some(asked)) => {
            right.extend(bar(elapsed, asked, &[], SHORT_BAR, hue, theme));
            let left = round_label(asked.saturating_sub(elapsed) / 1000 * 1000);
            right.push(Span::styled(format!("  {left} left"), grey));
        }
        _ => {
            right.push(Span::styled(word.clone(), strong));
            let ran = Times::of(details).map_or(elapsed, |job| job.ran);
            let took = (ran > 0 && !became).then(|| format!(" · {}", elapsed_label(ran)));
            let own = flag("arrived").then(|| " · on its own".to_owned());
            right.extend(
                took.into_iter()
                    .chain(own)
                    .map(|more| Span::styled(more, grey)),
            );
        }
    }
    let mut rows = Vec::new();
    let timeline = |at, what| timeline(at, what, grey);
    let times = Times::of(details);
    let (how, end) = match standing {
        Standing::Running => ("when", "ran out"),
        _ => ("while", "was open"),
    };
    let open = match asked {
        _ if flag("detached") => "  the turn ended here".to_owned(),
        Some(asked) => format!("  {how} a wait of {} {end}", round_label(asked)),
        None if flag("arrived") => "  with no wait open".to_owned(),
        None => String::new(),
    };
    let ended = vec![Span::styled(word, strong), Span::styled(open, grey)];
    let measured = |done, total, beads: &[u64], said: String| {
        let mut measure = bar(done, total, beads, BAR, hue, theme);
        measure.push(Span::styled(said, grey));
        Line::from(measure)
    };
    let limited = |limit| format!("  limit {}", round_label(limit));
    let became_job = |at| timeline(at, vec![Span::styled("became a job", grey)]);
    match (standing, times, asked.filter(|_| elapsed > 0)) {
        (Standing::Waiting, ..) => {}
        (Standing::Background, Some(job), _) => {
            rows.push(measured(
                job.after,
                job.limit,
                &[job.after],
                limited(job.limit),
            ));
            rows.push(became_job(job.after));
        }
        (_, Some(job), _) => {
            let beads = [job.after, job.ran];
            rows.push(measured(job.ran, job.limit, &beads, limited(job.limit)));
            rows.push(became_job(job.after));
            rows.push(timeline(job.ran, ended));
        }
        (_, None, Some(asked)) => {
            let said = format!("  of {}", round_label(asked));
            rows.push(measured(elapsed, asked, &[elapsed], said));
            rows.push(timeline(elapsed, ended));
        }
        (_, None, None) => {}
    }
    let shown = output(cell, standing, known);
    let head = title(mark, strong, &command, job.as_deref(), right, width, theme);
    Some(framed(head, rows, &shown, cell, width, theme, mode))
}

fn timeline(at: u64, mut what: Vec<Span<'static>>, grey: Style) -> Line<'static> {
    let mut spans = vec![Span::styled(format!("{:>7}  ", elapsed_label(at)), grey)];
    spans.append(&mut what);
    Line::from(spans)
}

/// A watcher's wake that carries its record is that watcher's card, not a callout of markup.
pub(crate) fn watched(details: Option<&Value>) -> Option<Cell> {
    let record = details?.get("watcher").cloned();
    let record: Option<WatcherJob> = record.and_then(|record| serde_json::from_value(record).ok());
    if record.is_none() && details?.get("rang").is_none() {
        return None;
    }
    let status = match record.as_ref().and_then(|record| record.triggered.as_ref()) {
        Some(WatcherTrigger::Failed) => ToolStatus::Failed,
        _ => ToolStatus::Done,
    };
    let printed = record
        .and_then(|record| record.last_output)
        .unwrap_or_default();
    Some(Cell::Tool(ToolCell {
        name: WATCH.to_owned(),
        call_id: String::new(),
        status,
        summary: String::new(),
        digest: None,
        preview: crate::transcript::preview_lines(&printed, 80, 40),
        elapsed_ms: 0,
        calls: 1,
        details: details?.clone(),
    }))
}

/// A wait that is no job: a watch's record as its card, and any other as one titled row that
/// says what is waited on and how it stands.
fn other(
    cell: &ToolCell,
    elapsed: u64,
    width: usize,
    theme: &Theme,
    mode: TranscriptMode,
) -> Option<Vec<Line<'static>>> {
    let details = &cell.details;
    if details
        .get("watcher")
        .is_some_and(|record| !record.is_null())
    {
        return watch(cell, width, theme, mode);
    }
    let text = |key: &str| details.get(key).and_then(Value::as_str);
    let label = |ms: Option<u64>| ms.map(round_label).unwrap_or_default();
    let grey = theme.quiet_style();
    let strong = |hue: Color| Style::default().fg(hue).add_modifier(Modifier::BOLD);
    let said = |word: &str, more: String| {
        vec![
            Span::styled(word.to_owned(), strong(theme.blue5)),
            Span::styled(more, grey),
        ]
    };
    let on = text("on").unwrap_or_default();
    let called = on.strip_prefix("exec://").map_or(on, |command| {
        command
            .rsplit_once("?every=")
            .map_or(command, |(head, _)| head)
    });
    let (mark, hue, subject, right) = if let Some(address) = text("rang") {
        let span = count(details, "firedAt")?.saturating_sub(count(details, "createdAt")?);
        let right = vec![
            Span::styled("came due", strong(theme.success)),
            Span::styled(format!(" · {}", elapsed_label(span)), grey),
        ];
        ('●', theme.success, address, right)
    } else if let Some(probe) = text("probe") {
        let (every, limit) = (count(details, "everyMs"), count(details, "limitMs"));
        let facts = format!(" · every {} · limit {}", label(every), label(limit));
        ('◷', theme.blue5, probe, said("watching", facts))
    } else if let Some(address) = text("address") {
        // A hold that ended before its time armed nothing: nothing waits any more.
        let word = match details.get("waiting") == Some(&Value::Bool(true)) {
            true => "not met",
            false => "waiting",
        };
        ('◷', theme.blue5, address, said(word, String::new()))
    } else if cell.status == ToolStatus::Running {
        let right = match yi_types::job::asked_ms(details) {
            Some(hold) => {
                let mut right = bar(elapsed, hold, &[], SHORT_BAR, theme.blue5, theme);
                let left = round_label(hold.saturating_sub(elapsed) / 1000 * 1000);
                right.push(Span::styled(format!("  {left} left"), grey));
                right
            }
            None => said("waiting", String::new()),
        };
        ('◷', theme.blue5, called, right)
    } else {
        return None;
    };
    let head = title(mark, strong(hue), subject, None, right, width, theme);
    Some(vec![head])
}

/// The card of a watch: a row for each time what it saw changed, then how it ended, or that it
/// had not when the hold on it did.
fn watch(
    cell: &ToolCell,
    width: usize,
    theme: &Theme,
    mode: TranscriptMode,
) -> Option<Vec<Line<'static>>> {
    let record: WatcherJob = serde_json::from_value(cell.details.get("watcher")?.clone()).ok()?;
    let (created, fired) = (
        count(&cell.details, "createdAt")?,
        count(&cell.details, "firedAt")?,
    );
    let (mark, word, hue) = match record.triggered.as_ref() {
        Some(trigger) => {
            let hue = match trigger {
                WatcherTrigger::Succeeded => theme.success,
                WatcherTrigger::Failed => theme.error,
                WatcherTrigger::Stalled | WatcherTrigger::TimedOut => theme.warning,
                WatcherTrigger::Other(_) => theme.blue5,
            };
            let (mark, word) = trigger.shown();
            (mark, word, hue)
        }
        None => ('◷', "not met", theme.blue5),
    };
    let (grey, strong) = (
        theme.quiet_style(),
        Style::default().fg(hue).add_modifier(Modifier::BOLD),
    );
    let since = |at: u64| at.saturating_sub(created);
    let held = usize::try_from(record.changed).unwrap_or(usize::MAX);
    let earlier = held.saturating_sub(record.changes.len());
    let mut rows = Vec::new();
    if earlier > 0 {
        let (noun, kept) = (plural(earlier, "change"), record.changes.len());
        let more = format!("… {earlier} earlier {noun} (the watch keeps its latest {kept})");
        rows.push(Line::from(Span::styled(more, theme.dim_style())));
    }
    for change in &record.changes {
        let saw = vec![Span::styled(change.saw.clone(), grey)];
        rows.push(timeline(since(change.at), saw, grey));
    }
    let reason = match &record.trigger_reason {
        Some(reason) => reason.as_str(),
        None => "the hold ended, and nothing watches it now",
    };
    let ended = vec![
        Span::styled(word.to_owned(), strong),
        Span::styled(format!("  {reason}"), grey),
    ];
    rows.push(timeline(since(fired), ended, grey));
    let facts = format!(
        " · {} · {} probes",
        elapsed_label(since(fired)),
        record.probe_count
    );
    let right = vec![
        Span::styled(word.to_owned(), strong),
        Span::styled(facts, grey),
    ];
    let probe = record.spec.probe.split_whitespace().collect::<Vec<_>>();
    let head = title(mark, strong, &probe.join(" "), None, right, width, theme);
    let printed: Vec<String> = (cell.preview.iter())
        .filter(|row| !(row.starts_with('[') && row.contains(" probes]")))
        .cloned()
        .collect();
    Some(framed(head, rows, &printed, cell, width, theme, mode))
}

/// The card around `rows`: its titled rule, the last lines of `shown` the view keeps, with a
/// count of the lines held back above them, and the closing rule.
fn framed(
    head: Line<'static>,
    mut rows: Vec<Line<'static>>,
    shown: &[String],
    cell: &ToolCell,
    width: usize,
    theme: &Theme,
    mode: TranscriptMode,
) -> Vec<Line<'static>> {
    let failed = cell.status == ToolStatus::Failed;
    let keep = match mode {
        TranscriptMode::Normal => 0,
        TranscriptMode::Thinking => {
            crate::budget::shown_rows(crate::budget::card_rows(theme.rows, failed), shown.len())
        }
        TranscriptMode::Verbose => shown.len(),
    };
    let from = shown.len().saturating_sub(keep);
    let (above, tail) = shown.split_at_checked(from).unwrap_or((shown, &[]));
    let omitted = above.iter().find_map(|row| {
        let hidden = row.strip_prefix("… ")?.strip_suffix(" more lines")?;
        hidden.parse::<usize>().ok()?.checked_sub(1)
    });
    let hidden = above.len().saturating_add(omitted.unwrap_or(0));
    if hidden > 0 && keep > 0 {
        let more = format!("… {hidden} more lines");
        rows.push(Line::from(Span::styled(more, theme.dim_style())));
    }
    let inner = width.saturating_sub(INDENT.len()).max(1);
    let fold = match mode {
        TranscriptMode::Verbose => crate::cell::REVEAL_ROWS,
        _ => crate::cell::ELIDED_ROWS,
    };
    for row in crate::result_paint::body("bash", "", tail, false, theme) {
        rows.extend(crate::wrap::capped(&row, inner, "", theme, fold));
    }
    let mut out = vec![head];
    let rule = Span::styled("─".repeat(width), theme.dim_style());
    let closing = (!rows.is_empty()).then(|| Line::from(rule));
    for row in rows {
        let mut spans = vec![Span::raw(INDENT)];
        let inked = |span: Span<'static>| Span::styled(span.content, row.style.patch(span.style));
        spans.extend(row.spans.into_iter().map(inked));
        out.push(crate::wrap::fit(Line::from(spans), width.max(1)));
    }
    out.extend(closing);
    out
}

/// The titled rule: mark and subject on the left, the standing flush right, a rule between.
fn title(
    mark: char,
    strong: Style,
    command: &str,
    job: Option<&str>,
    right: Vec<Span<'static>>,
    width: usize,
    theme: &Theme,
) -> Line<'static> {
    let tone = strong.remove_modifier(Modifier::BOLD);
    let subject = match command {
        "" => job.unwrap_or("job"),
        command => command,
    };
    let lead = format!("── {mark} ").width();
    let side: usize = right.iter().map(|span| span.content.width()).sum();
    let right = match width.checked_sub(lead + side + 12) {
        Some(_) => right,
        None => Vec::new(),
    };
    let side: usize = right.iter().map(|span| span.content.width()).sum();
    let tail = if side > 0 { side + 1 } else { 0 };
    let room = width.saturating_sub(lead + tail + 3).max(1);
    let subject = crate::wrap::clipped(subject, room);
    let rule = width.saturating_sub(lead + subject.width() + 1 + tail);
    let said = Style::default().fg(theme.text).add_modifier(Modifier::BOLD);
    let mut spans = vec![
        Span::styled("── ", tone),
        Span::styled(format!("{mark} "), strong),
        Span::styled(subject, said),
        Span::styled(format!(" {}", "─".repeat(rule)), tone),
    ];
    if side > 0 {
        spans.push(Span::raw(" "));
        spans.extend(right);
    }
    crate::wrap::fit(Line::from(spans), width.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(done: u64, total: u64, bead: Option<u64>) -> String {
        let theme = Theme::new(crate::colors::ColorTier::TrueColor, true);
        let beads: Vec<u64> = bead.into_iter().collect();
        let spans = bar(done, total, &beads, 10, theme.blue5, &theme);
        spans.iter().map(|span| span.content.as_ref()).collect()
    }

    /// Dies with a bar that overflows its measure or divides by a limit of zero: a job backgrounded
    /// past its own limit, and a record with no limit, are both things the tool can write.
    #[test]
    fn a_bar_reads_empty_at_nothing_full_at_its_limit_and_no_fuller_past_it() {
        assert_eq!(drawn(0, 600, None), "──────────");
        assert_eq!(drawn(60, 600, Some(60)), "━●────────");
        assert_eq!(drawn(600, 600, Some(600)), "━━━━━━━━━●");
        assert_eq!(drawn(601, 600, Some(601)), "━━━━━━━━━●");
        assert_eq!(drawn(5, 0, Some(5)), "●─────────");
    }
}
