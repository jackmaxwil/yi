use serde_json::Value;
use yi_types::message::{AgentMessage, Content, StopReason, UserContent, shown_text as shown};

pub(crate) fn text_of(content: &[Content]) -> String {
    content
        .iter()
        .filter_map(shown)
        .collect::<Vec<_>>()
        .join("\n")
}

/// An assistant message's text blocks, one paragraph each.
pub(crate) fn prose_of(content: &[Content]) -> String {
    let mut out = String::new();
    prose_into(content, &mut out);
    out
}

pub(crate) fn prose_into(content: &[Content], out: &mut String) {
    out.clear();
    for text in content
        .iter()
        .filter_map(shown)
        .filter(|text| !text.is_empty())
    {
        out.extend([if out.is_empty() { "" } else { "\n\n" }, text]);
    }
}

/// Incident: a raw tab is one cell to ratatui and a tab stop to the terminal, so card rows spilled
/// past the pane edge. Tabs take a fixed width: a card re-seats a read's `12:` behind its gutter.
pub fn show_controls(text: &str) -> String {
    crate::markdown::inline_tabs(text)
        .chars()
        .map(crate::term::control_picture)
        .collect()
}

/// Incident: the edit cell drew only the patch, so a caller check the model quoted never reached
/// the screen. A diff carries neither the `syntax:` verdicts nor the trailing ripwire block.
pub(crate) fn result_preview(text: &str, details: &Value) -> Vec<String> {
    if details.get("patch").is_none() {
        return preview_lines(text, 4_000, 2_000);
    }
    let header = |line: &str| line.starts_with('[') && line.ends_with(']') && line.contains('#');
    let files = text.lines().filter(|line| header(line)).count();
    let (mut block, mut file) = (false, None);
    let mut rows = Vec::new();
    for line in text.lines() {
        block |= line.starts_with("[ripwire check");
        if !block && header(line) {
            file = Some(line);
        } else if block || line.starts_with("syntax: ") {
            // Invariant: a multi-file edit's verdicts are unreadable without the file each names.
            rows.extend(file.take().filter(|_| files > 1));
            rows.push(line);
        }
    }
    rows.into_iter().map(show_controls).collect()
}

/// The tool's own picks beat the view's window: the same lines the model read, cut to what a
/// card can show, with each hidden run counted. Absent for every tool that picks nothing.
pub(crate) fn card_rows(details: &Value) -> Option<Vec<String>> {
    let card = details.get("card")?;
    let mut rows = Vec::new();
    for window in card.get("windows")?.as_array()? {
        let gap = window.get("gap").and_then(Value::as_u64).unwrap_or(0);
        if gap > 0 {
            rows.push(hidden_notice(gap));
        }
        for line in window.get("lines")?.as_array()? {
            if let Some(line) = line.as_str() {
                rows.push(show_controls(line));
            }
        }
    }
    let tail = card.get("tail").and_then(Value::as_u64).unwrap_or(0);
    if tail > 0 {
        rows.push(hidden_notice(tail));
    }
    Some(rows)
}

pub(crate) fn hidden_notice(hidden: impl std::fmt::Display) -> String {
    format!("… {hidden} more lines")
}

pub(crate) fn hidden_count(row: &str) -> Option<usize> {
    row.strip_prefix("… ")?
        .strip_suffix(" more lines")?
        .parse()
        .ok()
}

/// The tool whose call ends a turn; its draft becomes the reply, so it draws no card.
pub(crate) const ANSWER_TOOL: &str = "answer";

/// An `answer` with a `text` body replaces the prose beside it; a summary alone heads that prose.
pub(crate) fn answers_with_body(content: &[Content]) -> bool {
    content.iter().any(|block| {
        matches!(block, Content::ToolCall { name, arguments, .. } if name == ANSWER_TOOL
            && arguments.get("text").and_then(Value::as_str).is_some_and(|text| !text.trim().is_empty()))
    })
}

/// The head says what ran and the tail how it ended, and a command's error is
/// in the tail — keeping ten head lines dropped the half worth reading.
pub(crate) fn preview_lines(text: &str, head: usize, tail: usize) -> Vec<String> {
    let compact = text.len() <= 256 * 1024 && !text.contains('\n');
    let pretty = (compact && text.starts_with(|c| "{[".contains(c)))
        .then(|| serde_json::from_str::<Value>(text).ok())
        .flatten()
        .and_then(|value| serde_json::to_string_pretty(&value).ok());
    let text = pretty.as_deref().unwrap_or(text);
    let lines: Vec<&str> = text.lines().collect();
    ends(&lines, head, tail)
}

fn ends(lines: &[&str], head: usize, tail: usize) -> Vec<String> {
    let last = lines.len().saturating_sub(tail);
    let shown = |rows: &[&str]| {
        rows.iter()
            .map(|row| show_controls(row))
            .collect::<Vec<_>>()
    };
    match (lines.get(..head), lines.get(head..last), lines.get(last..)) {
        (Some(first), Some(middle), Some(rest)) if !middle.is_empty() => {
            let mut rows = shown(first);
            rows.push(hidden_notice(rows_total(middle)));
            rows.extend(shown(rest));
            rows
        }
        _ => shown(lines),
    }
}

/// What a folded card draws from: the tool's own picks, else both ends of the kept rows.
pub(crate) fn folded_rows(kept: &[String], details: &Value) -> Vec<String> {
    let Some(mut rows) = card_rows(details) else {
        let kept: Vec<&str> = kept.iter().map(String::as_str).collect();
        return ends(&kept, 80, 40);
    };
    drop_told(&mut rows, details);
    rows
}

/// Drops the rows the card says elsewhere, and the blanks they leave at the end.
pub(crate) fn drop_told(rows: &mut Vec<String>, details: &Value) {
    let code = details.get("exitCode").and_then(Value::as_i64);
    let told = code
        .filter(|code| *code != 0)
        .map(|code| format!("exit code: {code}"));
    rows.retain(|row| {
        !row.starts_with(yi_types::todo_row::OPEN) && Some(row.trim()) != told.as_deref()
    });
    while rows.last().is_some_and(|row| row.trim().is_empty()) {
        rows.pop();
    }
}

pub(crate) fn rows_total(rows: &[impl AsRef<str>]) -> usize {
    rows.iter().fold(0usize, |total, row| {
        total.saturating_add(hidden_count(row.as_ref()).unwrap_or(1))
    })
}

pub(crate) fn thinking_of(content: &[Content]) -> String {
    let mut out = String::new();
    thinking_into(content, &mut out);
    out
}

pub(crate) fn thinking_into(content: &[Content], out: &mut String) {
    out.clear();
    let mut first = true;
    for c in content {
        if let Content::Thinking { thinking, .. } = c {
            if !std::mem::take(&mut first) {
                out.push('\n');
            }
            out.push_str(thinking);
        }
    }
}

pub(crate) fn user_text(content: &UserContent) -> String {
    match content {
        UserContent::Text(text) => text.clone(),
        UserContent::Blocks(blocks) => text_of(blocks),
    }
}

/// The edit tool takes only a `patch`; its target lives in the patch's own `[path#TAG]`
/// headers. Without this the cell renders a bare `edit` naming nothing it touched.
pub(crate) fn patch_paths(patch: &str) -> Vec<&str> {
    let mut paths: Vec<&str> = patch
        .lines()
        .filter_map(|line| line.strip_prefix('[')?.split_once('#'))
        .map(|(path, _)| path)
        .collect();
    paths.dedup();
    paths
}

fn patch_targets(patch: &str) -> String {
    let paths = patch_paths(patch);
    match paths.split_first() {
        None => String::new(),
        Some((first, [])) => (*first).to_owned(),
        Some((first, rest)) => format!("{first} +{} more", rest.len()),
    }
}

/// Incident: a command drawn on one row was coloured from that row, so a heredoc's Python read
/// as shell; a cell keeps the lines it was called with, as it keeps a notebook cell's code.
pub(crate) fn card_source(args: &Value) -> Value {
    serde_json::json!({
        "code": args.get("code"),
        "command": args.get("command"),
        "todo": args.get("todo"),
    })
}

/// A result's own record replaces the call's; the command it ran, and what a job call asked
/// and of which job, ride along.
pub(crate) fn settled(called: &Value, result: Value) -> Value {
    let mut details = match result {
        Value::Null => Value::Object(serde_json::Map::new()),
        result => result,
    };
    for key in [
        "command",
        "job",
        "wait",
        "kill",
        "jobCall",
        "jobCommand",
        crate::links::KEY,
    ] {
        let asked = called.get(key).filter(|asked| !asked.is_null());
        if let (Some(asked), Some(kept)) = (asked, details.as_object_mut()) {
            kept.entry(key).or_insert(asked.clone());
        }
    }
    details
}

pub(crate) fn card_head(tool: &str, args: &Value) -> String {
    crate::cell::ToolCell::summary_of(tool, &arg_summary(tool, args, true))
}

pub(crate) fn arg_summary(tool: &str, args: &Value, whole: bool) -> String {
    if tool == "ask_user"
        && let Some(question) = crate::question::Question::from_args(args)
    {
        return question.row();
    }
    if tool == "edit" {
        let targets = args
            .get("patch")
            .and_then(Value::as_str)
            .map(patch_targets)
            .unwrap_or_default();
        if !targets.is_empty() {
            return targets;
        }
    }
    let arg = match tool {
        "bash" => args.get("command"),
        "read" | "edit" | "write" => args.get("path"),
        "grep" => args.get("pattern"),
        "web_search" => args.get("query"),
        "ipython" => args.get("code"),
        _ => None,
    };
    match arg.and_then(Value::as_str) {
        Some(text) => {
            let whole = whole && tool == "bash";
            let shown = if whole {
                text
            } else {
                text.lines().next().unwrap_or("")
            };
            let text = shown.split_whitespace().collect::<Vec<_>>().join(" ");
            crate::wrap::clipped(&text, if whole { usize::MAX } else { 120 })
        }
        None => String::new(),
    }
}

pub(crate) fn search_digest(details: &Value) -> Option<String> {
    let count = details.get("citationCount")?.as_u64()?;
    let count = usize::try_from(count).unwrap_or(usize::MAX);
    let citations = crate::cell::count_label(count, "citation");
    match details.get("costUsd").and_then(Value::as_f64) {
        Some(cost) => Some(format!(
            "{citations} · {}",
            yi_types::message::fmt_cost(cost, false)
        )),
        None => Some(citations),
    }
}

/// A slice renders under the context it continues and keeps only its own rows; the rail header
/// stays with the slice that opened the block.
pub(crate) fn paint_slice(
    app: &crate::app::App,
    slice: &str,
) -> (
    Vec<ratatui::text::Line<'static>>,
    Option<crate::highlight::Lang>,
) {
    let width = app
        .content_width()
        .saturating_sub(crate::cell::gutter_cols());
    let mut lang = app.live_lang.clone();
    let quiet = crate::markdown::quiet(&app.theme);
    let theme = if app.live_reopen.is_some() {
        &quiet
    } else {
        &app.theme
    };
    if slice.is_empty() {
        return (Vec::new(), lang);
    }
    let render = |source: &str, continued: bool, lang: &mut Option<crate::highlight::Lang>| {
        crate::markdown::render_stream(source, width, theme, continued, lang)
    };
    if let Some(open) = &app.live_reopen {
        // An empty code row ends the context, so the slice's rows follow code as in the whole.
        let context = format!("{open}\n\n");
        let drawn = render(&context, true, &mut lang.clone()).len();
        let mut rows = render(&format!("{context}{slice}"), true, &mut lang);
        return (rows.split_off(drawn.min(rows.len())), lang);
    }
    let slice = escaped(slice, app.live_seam.mid);
    let draw = |text: &str| render(text, false, &mut None);
    if let Some(rows) = app
        .live_seam
        .stub
        .as_deref()
        .and_then(|stub| under(stub, &slice, draw))
    {
        return (rows, lang);
    }
    let rows = render(&slice, false, &mut lang);
    (rows, lang)
}

/// A slice cut mid-paragraph is prose; when the parser would read it as another block, the
/// escape says so: pipes outside code in a table's first row, else its first mark.
pub(crate) fn escaped(slice: &str, mid: bool) -> std::borrow::Cow<'_, str> {
    use pulldown_cmark::{Event, Options, Parser, Tag};
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES;
    let block = match Parser::new_ext(slice, options).next() {
        Some(Event::Start(tag)) if mid && !matches!(tag, Tag::Paragraph) => tag,
        _ => return std::borrow::Cow::Borrowed(slice),
    };
    let lead = slice.len() - slice.trim_start_matches([' ', '\t']).len();
    let (indent, rest) = slice.split_at(lead);
    // A backslash escapes only punctuation; before a letter it prints. An ordered marker's
    // mark is its delimiter, after the digits (`2024\. `).
    if !matches!(block, Tag::Table(_)) {
        let mark = rest.trim_start_matches(|ch: char| ch.is_ascii_digit());
        let number = rest.get(..rest.len() - mark.len()).unwrap_or_default();
        return match mark.starts_with(|ch: char| ch.is_ascii_punctuation()) {
            true => std::borrow::Cow::Owned(format!("{indent}{number}\\{mark}")),
            false => std::borrow::Cow::Borrowed(slice),
        };
    }
    let (first, after) = rest.split_at(rest.find('\n').unwrap_or(rest.len()));
    let mut code = false;
    let mut out = String::from(indent);
    for ch in first.chars() {
        code ^= ch == '`';
        if ch == '|' && !code {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push_str(after);
    std::borrow::Cow::Owned(out)
}

/// A slice's own rows under `context`, or `None` when the context's rows do not lead the whole
/// (the slice alone then loses its hang but no word).
pub(crate) fn under(
    context: &str,
    slice: &str,
    render: impl Fn(&str) -> Vec<ratatui::text::Line<'static>>,
) -> Option<Vec<ratatui::text::Line<'static>>> {
    let drawn = render(context);
    let mut rows = render(&format!("{context}{slice}"));
    let text = |row: &ratatui::text::Line<'_>| row.to_string().trim_end().to_owned();
    let leads =
        rows.len() >= drawn.len() && rows.iter().zip(&drawn).all(|(a, b)| text(a) == text(b));
    leads.then(|| rows.split_off(drawn.len()))
}

/// The live tail with open strong, strike and code spans closed, so `**bold wor` renders bold
/// now instead of shifting when its closer arrives. Only a run after a space, before a word.
pub(crate) fn close_spans(tail: &str) -> std::borrow::Cow<'_, str> {
    if crate::markdown::open_fence(tail) {
        return std::borrow::Cow::Borrowed(tail);
    }
    let from = tail.rfind("\n\n").map_or(0, |at| at + 2);
    let chars: Vec<char> = tail.get(from..).unwrap_or_default().chars().collect();
    let mut open: Vec<(char, usize)> = Vec::new();
    let mut code: Option<usize> = None;
    let mut at = 0;
    while let Some(&ch) = chars.get(at) {
        let run = chars
            .get(at..)
            .unwrap_or_default()
            .iter()
            .take_while(|next| **next == ch)
            .count();
        let before = at.checked_sub(1).and_then(|back| chars.get(back)).copied();
        let after = chars.get(at + run).copied();
        let opens = before.is_none_or(char::is_whitespace);
        match (ch, code) {
            ('`', Some(length)) if run == length => code = None,
            ('`', None) if opens && after.is_some_and(|next| !next.is_whitespace()) => {
                code = Some(run);
            }
            ('*' | '_' | '~', None) if run == 2 => {
                if open.last() == Some(&(ch, run))
                    && before.is_some_and(|back| !back.is_whitespace())
                {
                    open.pop();
                } else if opens && after.is_some_and(char::is_alphanumeric) {
                    open.push((ch, run));
                }
            }
            _ => {}
        }
        at += run;
    }
    if open.is_empty() && code.is_none() {
        return std::borrow::Cow::Borrowed(tail);
    }
    // A closer after whitespace is not right-flanking and would print, so it goes before it.
    let body = tail.trim_end();
    let mut closed = body.to_owned();
    if let Some(length) = code {
        closed.push_str(&"`".repeat(length));
    }
    for (ch, run) in open.iter().rev() {
        closed.extend(std::iter::repeat_n(*ch, *run));
    }
    closed.push_str(tail.get(body.len()..).unwrap_or_default());
    std::borrow::Cow::Owned(closed)
}

/// A tail ending inside a fence renders its opener and last `rows` lines, the rows it shows.
/// Incident: a thought's open fence never commits, and all of it cost 2.4 ms a frame at 60 KB.
pub(crate) fn fence_tail(tail: &str, rows: usize) -> std::borrow::Cow<'_, str> {
    let lines: Vec<&str> = tail.split_inclusive('\n').collect();
    let opener = lines
        .iter()
        .rposition(|line| line.trim_start().starts_with("```"));
    match opener {
        Some(at) if crate::markdown::open_fence(tail) && lines.len() - at > rows + 1 => {
            let kept = lines.get(lines.len() - rows..).unwrap_or_default().concat();
            std::borrow::Cow::Owned(format!(
                "{}{kept}",
                lines.get(at).copied().unwrap_or_default()
            ))
        }
        _ => std::borrow::Cow::Borrowed(tail),
    }
}

/// Who wrote a transcript cell a menu can act on, and so which ledger entry drew it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Said {
    User,
    Assistant,
    Thought,
}

/// The cells one message entry draws, by kind and source, as replay draws them.
pub fn said_in(entry: &yi_types::entry::Entry) -> Vec<(Said, String)> {
    use yi_types::message::{AgentMessage, Content};
    let yi_types::entry::Entry::Message {
        message, timestamp, ..
    } = entry
    else {
        return Vec::new();
    };
    match message {
        // A host message (a heartbeat, a nudge) draws as a notice, never as a typed prompt.
        AgentMessage::User {
            content,
            attribution,
            ..
        } if attribution.reads_as_typed(*timestamp) => vec![(Said::User, user_text(content))],
        AgentMessage::User { .. } => Vec::new(),
        AgentMessage::Assistant { content, .. } => {
            let mut said: Vec<(Said, String)> = content
                .iter()
                .filter_map(|block| match block {
                    Content::Thinking {
                        thinking, redacted, ..
                    } if *redacted != Some(true) && !thinking.trim().is_empty() => {
                        Some((Said::Thought, thinking.clone()))
                    }
                    _ => None,
                })
                .collect();
            let prose = prose_of(content);
            if !prose.is_empty() {
                said.push((Said::Assistant, prose));
            }
            said
        }
        _ => Vec::new(),
    }
}

/// The parent stream's prose cells, so the appended answer can take back the ones it repeats.
#[derive(Debug, Default)]
pub(crate) struct AnswerTrack {
    pub(super) parent: bool,
    turned: bool,
    spoke: bool,
    appended: bool,
    bodied: bool,
    message: Vec<usize>,
    /// Invariant: only uncut cells of this run's drafts: replies beside an `answer` or plain stops.
    withheld: Vec<usize>,
    canonical: Vec<usize>,
    candidate: Vec<usize>,
    /// Invariant: a job or watcher woke the answered turn, so only an edit of the answer shows.
    reconciling: bool,
    over: bool,
}

impl AnswerTrack {
    pub(crate) fn reconciling(&self) -> bool {
        self.reconciling
    }

    /// Whether the turn has ended, so what comes next opens one: no stored entry says it did.
    pub(crate) fn over(&self) -> bool {
        self.over
    }

    pub(crate) fn reconcile(&mut self) {
        if !self.canonical.is_empty() {
            self.reconciling = true;
            // The prose of a plain-text answer is the answer now, not a draft to take back.
            (self.withheld, self.bodied, self.over) = (Vec::new(), false, false);
        }
    }

    /// Incident: this forgot the delivered answer too, and a job's turn is a run of its own, so
    /// an edit of the answer had nothing to change and its note stood below as a second answer.
    pub(crate) fn start_run(&mut self) {
        let canonical = std::mem::take(&mut self.canonical);
        *self = Self {
            canonical,
            ..Self::default()
        };
    }

    /// Ends the woken turn, and returns the cells it wrote beside the answer.
    pub(crate) fn settle(&mut self) -> Vec<usize> {
        match std::mem::take(&mut self.reconciling) {
            true => std::mem::take(&mut self.candidate),
            false => Vec::new(),
        }
    }

    pub(crate) fn seal(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn canonical(&self) -> &[usize] {
        &self.canonical
    }

    /// Incident: older sessions recorded a wake's note as `revised`, and it hid the answer; after
    /// a wake only a revision marked `edited` takes the answer's place.
    pub(crate) fn projection(
        &mut self,
        outcome: &str,
        edited: bool,
    ) -> Option<(Vec<usize>, Vec<usize>, bool)> {
        let candidate = std::mem::take(&mut self.candidate);
        if outcome == "candidate" {
            // The delivered prose is no draft: a later reply through `answer` leaves it.
            self.withheld.retain(|cell| !candidate.contains(cell));
            (self.canonical, self.reconciling) = (candidate, false);
            return None;
        }
        let revised = outcome == "revised" && (edited || !self.reconciling);
        (revised || self.reconciling || outcome == "unchanged")
            .then(|| (self.canonical.clone(), candidate, revised))
    }

    pub(super) fn turn(&mut self) {
        (self.turned, self.spoke) = (true, false);
    }

    /// Opens a parent reply; an appended answer returns the draft cells it repeats.
    pub(crate) fn open_message(&mut self, appended: bool) -> Vec<usize> {
        (self.parent, self.appended) = (true, appended);
        self.message.clear();
        let mut stale = match self.reconciling {
            true => std::mem::take(&mut self.candidate),
            false => Vec::new(),
        };
        if appended {
            let withheld = std::mem::take(&mut self.withheld);
            if std::mem::take(&mut self.bodied) {
                stale.extend(withheld);
            }
        }
        stale
    }

    /// Live, the loop appends the answer inside the turn whose reply called it; a stream with no
    /// turn events marks none.
    pub(super) fn open_live(&mut self) -> Vec<usize> {
        let appended = std::mem::replace(&mut self.spoke, true) && self.turned;
        self.open_message(appended)
    }

    /// Invariant: a refused answer holds the draft beside it, so the resubmission leaves it.
    pub(crate) fn called(&mut self, is_error: bool, ends: Option<bool>) {
        self.bodied |= is_error;
        self.over |= ends == Some(true);
    }

    pub(crate) fn wrote(&mut self, before: usize, after: usize) {
        if self.parent && after > before {
            self.message.push(before);
        }
    }

    pub(crate) fn close_message(&mut self, message: &AgentMessage) {
        // Live, a tool result ends here too, and would forget the prose its call was made beside.
        let AgentMessage::Assistant {
            content,
            stop_reason,
            ..
        } = message
        else {
            return;
        };
        self.candidate = self.message.clone();
        if !self.appended {
            let calls = content
                .iter()
                .filter(|b| matches!(b, Content::ToolCall { .. }));
            let answers = (calls.clone())
                .any(|b| matches!(b, Content::ToolCall { name, .. } if name == ANSWER_TOOL));
            let cut = matches!(
                stop_reason,
                StopReason::Length | StopReason::Error | StopReason::Aborted
            );
            let plain = *stop_reason == StopReason::Stop && calls.count() == 0;
            self.over = plain;
            if (answers && !cut) || plain {
                self.bodied |= plain || answers_with_body(content);
                self.withheld.append(&mut self.message);
            }
        }
        self.message.clear();
        (self.parent, self.appended) = (false, false);
    }
}

#[cfg(test)]
mod card_tests {
    use super::card_rows;
    use serde_json::json;

    #[test]
    fn the_tools_picks_are_what_the_card_draws() {
        let details = json!({
            "exitCode": 1,
            "card": {
                "windows": [
                    {"gap": 0, "lines": [
                        "FAILED tests/test_card.py::test_rows",
                        "E       AssertionError: 1 != 2",
                    ]},
                    {"gap": 226, "lines": ["3 failed, 211 passed in 42.10s"]},
                ],
                "tail": 0,
            },
        });
        let rows = card_rows(&details).unwrap_or_default();
        assert_eq!(
            rows,
            vec![
                "FAILED tests/test_card.py::test_rows",
                "E       AssertionError: 1 != 2",
                "… 226 more lines",
                "3 failed, 211 passed in 42.10s",
            ]
        );
    }

    #[test]
    fn a_trailing_gap_is_counted_after_the_last_window() {
        let details = json!({"card": {"windows": [{"gap": 0, "lines": ["ok"]}], "tail": 17}});
        assert_eq!(
            card_rows(&details).unwrap_or_default(),
            vec!["ok", "… 17 more lines"]
        );
    }
}
