//! The kinds of notice every surface draws, and how one is read from what it carries: the
//! chat of the TUI, the console and the desktop app give a kind one mark and one meaning.

use serde_json::Value;

use crate::status_mark::StatusMark;

/// What a notice asks of its reader. The first five are for the person; a note is
/// information, and `Model` is host text the model reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Failed,
    Refused,
    Warning,
    NeedsYou,
    /// The second opinion a person asked for: its lines are the message, not detail under a head.
    Advice,
    Note,
    Model,
}

const CLASSES: [&str; 6] = [
    "refusal",
    "tool",
    "provider",
    "transport",
    "invariant",
    "harness",
];

/// The error class a refused or failed start carries as its last word, `[refusal:lane]`: what
/// was said before it, the class's kind and its detail.
pub fn class(text: &str) -> Option<(&str, &str, &str)> {
    let (said, tag) = text.trim_end().strip_suffix(']')?.rsplit_once('[')?;
    let (kind, detail) = tag.split_once(':')?;
    CLASSES.contains(&kind).then_some((said, kind, detail))
}

impl Level {
    /// Invariant: a kind is read from what the notice carries, its source word, its error class
    /// or its advisory severity, and never guessed from its prose. The second value is its tag.
    pub fn of<'a>(source: Option<&str>, text: &'a str) -> (Self, Option<&'a str>) {
        let severity = || {
            let (_, rest) = text.split_once("severity=\"")?;
            rest.split_once('"').map(|(is, _)| is)
        };
        match source.and_then(|source| source.split([' ', '_']).next()) {
            Some("advisory") => match severity() {
                Some("hold") => (Self::NeedsYou, Some("hold")),
                Some("warn") => (Self::Warning, None),
                _ => (Self::Note, None),
            },
            Some("provider" | "editor") => (Self::Failed, None),
            Some("kernel" | "spend" | "cache" | "classifier" | "compaction" | "deadline") => {
                (Self::Warning, None)
            }
            Some("advice") => (Self::Advice, None),
            Some(_) => (Self::Model, None),
            None => match class(text) {
                Some((_, "refusal", detail)) => (Self::Refused, Some(detail)),
                Some((_, _, detail)) => (Self::Failed, Some(detail)),
                None => (Self::Note, None),
            },
        }
    }

    /// One terminal cell each, the failed and needs-you marks the status vocabulary's own.
    pub const fn mark(self) -> &'static str {
        match self {
            Self::Failed => StatusMark::Failed.glyph(),
            Self::Refused => "⊘",
            Self::Warning => "▲",
            Self::NeedsYou => StatusMark::NeedsYou.glyph(),
            Self::Advice => "◆",
            Self::Note => "·",
            Self::Model => "»",
        }
    }

    /// The word a kind shows when its notice names no source; a quiet kind shows none.
    pub const fn word(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Refused => "refused",
            Self::Warning => "warning",
            Self::NeedsYou => "needs you",
            Self::Advice => "advice",
            Self::Note | Self::Model => "",
        }
    }

    /// Whether the notice is for the person, and so drawn to be seen.
    pub const fn yours(self) -> bool {
        !matches!(self, Self::Note | Self::Model)
    }

    /// The word beside the mark: the source's first word, or the kind's own.
    pub fn shown(self, source: Option<&str>) -> &str {
        source.map_or(self.word(), |source| {
            source.split('_').next().unwrap_or(source)
        })
    }
}

/// The word a shown custom message is sourced by: its type, or its mail envelope.
pub fn source(custom_type: &str, details: Option<&Value>) -> String {
    let field = |key: &str| details.and_then(|details| details.get(key)?.as_str());
    match (custom_type, field("from"), field("to")) {
        ("agent_message" | "human_answer", Some(from), Some(to)) => {
            let kind = field("kind")
                .filter(|kind| *kind != "inform")
                .unwrap_or("mail");
            let from = if field("answeredBy") == Some("human") {
                "you"
            } else {
                from
            };
            format!("{kind} {from} → {to}")
        }
        _ => custom_type.to_owned(),
    }
}

/// Whether a custom message of this type is news that gets an answer of its own, even when a job's
/// or a watcher's turn is running as it lands.
pub fn is_news(custom_type: &str) -> bool {
    matches!(
        custom_type,
        "agent_message" | "discovery" | "goal_prompt" | "advice"
    )
}

fn is_advice_edge(row: &str) -> bool {
    row == "</advice>" || (row.starts_with("<advice ") && is_element_row(row))
}

/// The wrapper a producer puts round a body (`agent_message`, `reaped_child`) is one element.
fn is_element_row(row: &str) -> bool {
    row.strip_prefix('<')
        .and_then(|rest| rest.strip_suffix('>'))
        .is_some_and(|inner| !inner.contains(['<', '>']))
}

/// Advisories arrive as `<advisory …>text</advisory>` markup; the tags are
/// model-facing structure, not user content.
pub fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A notice's lines as a surface draws them: its class tag, its wrapper elements and blank
/// lines gone, and a lead that only repeats the shown word dropped from the first.
pub fn rows(source: Option<&str>, text: &str) -> Vec<String> {
    let (level, _) = Level::of(source, text);
    let lead = format!("[{}] ", level.shown(source));
    let said = match (source, class(text)) {
        (None, Some((said, ..))) => said,
        _ => text,
    };
    let rows = said.lines().map(|row| match source {
        Some("advisory") => strip_tags(row),
        // Advice quotes code: its indent and a lone tag are part of what it says.
        Some("advice") => row.trim_end().to_owned(),
        _ => row.trim().to_owned(),
    });
    let mut rows: Vec<String> = rows
        .filter(|row| match source {
            Some("advice") => !row.is_empty() && !is_advice_edge(row),
            _ => !row.is_empty() && !is_element_row(row),
        })
        .collect();
    if let Some(first) = rows.first_mut()
        && let Some(rest) = first.strip_prefix(&lead)
    {
        *first = rest.to_owned();
    }
    rows
}
