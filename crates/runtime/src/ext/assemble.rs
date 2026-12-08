use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use yi_types::model::SYSTEM_BLOCK_SEPARATOR;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    Identity,
    Doctrine,
    Mode,
    Lang,
    Protocol,
    Tool,
    User,
    Catalog,
    Schema,
}

impl Rank {
    fn label(self) -> &'static str {
        match self {
            Self::Identity => "identity",
            Self::Doctrine => "doctrine",
            Self::Mode => "mode",
            Self::Lang => "lang",
            Self::Protocol => "protocol",
            Self::Tool => "tool",
            Self::User => "user",
            Self::Catalog => "catalog",
            Self::Schema => "schema",
        }
    }

    fn parse(label: &str) -> Option<Self> {
        [
            Self::Identity,
            Self::Doctrine,
            Self::Mode,
            Self::Lang,
            Self::Protocol,
            Self::Tool,
            Self::User,
            Self::Catalog,
            Self::Schema,
        ]
        .into_iter()
        .find(|rank| rank.label() == label)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Slot {
    pub rank: Rank,
    pub name: String,
}

impl Slot {
    pub fn new(rank: Rank, name: &str) -> Self {
        Self {
            rank,
            name: name.to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Trust {
    Granted,
    Untrusted,
}

impl Trust {
    fn label(self) -> &'static str {
        match self {
            Self::Granted => "granted",
            Self::Untrusted => "untrusted",
        }
    }
}

const FENCE_SENTINEL: &str = "<<<";
const FENCE_ESCAPE: &str = "<\\<<";

#[derive(Debug, Clone, PartialEq)]
struct Yard {
    text: String,
    screen: Option<f64>,
}

#[derive(Debug, Clone, Default)]
pub struct PromptState {
    slots: BTreeMap<Slot, String>,
    yard: BTreeMap<(Trust, String), Yard>,
    built: BTreeSet<Slot>,
}

impl PromptState {
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.yard.is_empty()
    }

    pub fn attach(&mut self, slot: Slot, text: String) -> bool {
        let changed = self.slots.get(&slot).is_none_or(|current| current != &text);
        self.slots.insert(slot, text);
        changed
    }

    pub fn detach(&mut self, slot: &Slot) -> bool {
        self.slots.remove(slot).is_some()
    }

    pub fn has(&self, slot: &Slot) -> bool {
        self.slots.contains_key(slot)
    }

    pub fn slot_text(&self, slot: &Slot) -> Option<&str> {
        self.slots.get(slot).map(String::as_str)
    }

    pub fn attach_external(
        &mut self,
        source: &str,
        trust: Trust,
        text: &str,
        screen: Option<f64>,
    ) -> bool {
        let key = (trust, source.to_owned());
        let yard = Yard {
            text: sanitize(text).into_owned(),
            screen,
        };
        let changed = self.yard.get(&key) != Some(&yard);
        self.yard.insert(key, yard);
        changed
    }

    pub fn yard_is_empty(&self) -> bool {
        self.yard.is_empty()
    }

    pub(crate) fn yard_sources(&self) -> BTreeSet<String> {
        self.yard.keys().map(|(_, source)| source.clone()).collect()
    }

    pub fn assemble(&self) -> String {
        self.assemble_except(&BTreeSet::new())
    }

    /// The prompt without the `late` slots, whose text the transcript already carries.
    pub fn assemble_except(&self, late: &BTreeSet<Slot>) -> String {
        let mut blocks: Vec<String> = Vec::new();
        let base = |slot: &Slot| !late.contains(slot);
        let universal = self.render_slots(|slot| base(slot) && slot.rank <= Rank::Doctrine);
        if !universal.is_empty() {
            blocks.push(universal);
        }
        let trusted = self.render_slots(|slot| base(slot) && slot.rank > Rank::Doctrine);
        if !trusted.is_empty() {
            blocks.push(trusted);
        }
        let yard = self.render_yard();
        if !yard.is_empty() {
            blocks.push(yard);
        }
        blocks.join(SYSTEM_BLOCK_SEPARATOR)
    }

    fn render_slots(&self, keep: impl Fn(&Slot) -> bool) -> String {
        self.slots
            .iter()
            .filter(|(slot, _)| keep(slot))
            .map(|(_, text)| text.trim_end())
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    fn render_yard(&self) -> String {
        let mut out = String::new();
        for ((trust, source), yard) in &self.yard {
            if !out.is_empty() {
                out.push_str("\n\n");
            }
            out.push_str(&fence(source, trust.label(), &yard.text, yard.screen));
        }
        out
    }

    /// The slots attached so far are the build's own, which a resume rebuilds.
    pub fn seal_build(&mut self) {
        self.built = self.slots.keys().cloned().collect();
    }

    /// A build slot keeps its hash and size, never its text; a slot attached since keeps its
    /// text, and one attached after the first request is marked late.
    pub fn snapshot(&self, late: &BTreeSet<Slot>) -> Value {
        let slots: Vec<Value> = self
            .slots
            .iter()
            .map(|(slot, text)| {
                let (rank, name) = (slot.rank.label(), &slot.name);
                let sha256 = super::project::content_hash(text);
                let mut entry =
                    json!({"rank": rank, "name": name, "sha256": sha256, "bytes": text.len()});
                if let Value::Object(map) = &mut entry {
                    if !self.built.contains(slot) {
                        map.insert("text".into(), json!(text));
                    }
                    if late.contains(slot) {
                        map.insert("late".into(), json!(true));
                    }
                }
                entry
            })
            .collect();
        let yard: Vec<Value> = self
            .yard
            .iter()
            .map(|((trust, source), yard)| {
                let mut entry = json!({
                    "trust": trust.label(),
                    "source": source,
                    "text": yard.text,
                });
                if let (Some(screen), Value::Object(map)) = (yard.screen, &mut entry) {
                    map.insert("screen".into(), json!(screen));
                }
                entry
            })
            .collect();
        json!({"version": 2, "slots": slots, "yard": yard})
    }

    /// Re-attaches the yard and each recorded slot with text this build lacks (v1: every slot),
    /// and returns the restored slots marked late: their text rides the transcript.
    pub fn restore(&mut self, snapshot: &Value) -> BTreeSet<Slot> {
        let mut late = BTreeSet::new();
        for entry in snapshot
            .get("slots")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let rank = entry
                .get("rank")
                .and_then(Value::as_str)
                .and_then(Rank::parse);
            let name = entry.get("name").and_then(Value::as_str);
            let text = entry.get("text").and_then(Value::as_str);
            if let (Some(rank), Some(name), Some(text)) = (rank, name, text)
                && !self.has(&Slot::new(rank, name))
            {
                if entry.get("late") == Some(&Value::Bool(true)) {
                    late.insert(Slot::new(rank, name));
                }
                self.attach(Slot::new(rank, name), text.to_owned());
            }
        }
        for entry in snapshot
            .get("yard")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let source = entry.get("source").and_then(Value::as_str);
            let text = entry.get("text").and_then(Value::as_str);
            let trust = match entry.get("trust").and_then(Value::as_str) {
                Some("granted") => Trust::Granted,
                _ => Trust::Untrusted,
            };
            let screen = entry.get("screen").and_then(Value::as_f64);
            if let (Some(source), Some(text)) = (source, text) {
                self.attach_external(source, trust, text, screen);
            }
        }
        late
    }
}

/// The marks that reorder how a row reads, so a name or a model's text can pass for another.
pub fn bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// External text cannot close its fence, forge a trust label or split a cached block. Incident:
/// escaping before stripping let `<<\0<` re-form the sentinel; strip first, escape last.
pub(crate) fn sanitize(text: &str) -> std::borrow::Cow<'_, str> {
    // Incident: a bidi override reads a hostile filename backwards in a row or an ask.
    let hidden = |ch: char| (ch.is_control() && ch != '\n' && ch != '\t') || bidi_control(ch);
    let clean =
        |text: &str| escape_sentinel(&text.chars().filter(|ch| !hidden(*ch)).collect::<String>());
    if text.contains(FENCE_SENTINEL) || text.chars().any(hidden) {
        std::borrow::Cow::Owned(clean(text))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

/// Invariant: the fence id is the text's own hash, which the text cannot contain, so two
/// sessions over the same text share the bytes and the cache behind them.
pub(crate) fn fence(source: &str, trust: &str, text: &str, screen: Option<f64>) -> String {
    let digest = crate::fetch::content_hash(text);
    let id = digest.get(..16).unwrap_or(&digest);
    let mark = crate::classifier::screen_attr(screen);
    format!(
        "{FENCE_SENTINEL}yi-external {id} source=\"{}\" trust=\"{trust}\"{mark}>>>\n{text}\n{FENCE_SENTINEL}end-yi-external {id}>>>",
        sanitize(source),
    )
}

/// Incident: `replace` does not overlap and the escape ends in `<<`, so `<<<<yi-external` became
/// a live `<\<<<yi-external` header. Each pass lowers the overlapping `<<<` count, below `len`.
pub(crate) fn escape_sentinel(text: &str) -> String {
    let mut out = text.to_owned();
    for _ in 0..text.len() {
        if !out.contains(FENCE_SENTINEL) {
            break;
        }
        out = out.replace(FENCE_SENTINEL, FENCE_ESCAPE);
    }
    out
}

#[cfg(test)]
mod tests {
    /// A row or an ask must read in the order its bytes run.
    #[test]
    fn a_bidi_control_never_survives() {
        assert_eq!(
            super::sanitize("a\u{202E}b\u{2066}c\u{0007}d\ne"),
            "abcd\ne"
        );
    }
}
