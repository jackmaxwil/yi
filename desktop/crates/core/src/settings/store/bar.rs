//! The phone bar's middle slots: Changes and Terminal pinned in their places, then one slot
//! for the panel opened last from All, so the bar does not reshuffle under a thumb.

use std::borrow::Cow;

use serde_json::Value;

use crate::ids::SettingKey;
use crate::pane::PaneKind;
use crate::settings::schema::{Control, Setting, SettingValue, Store};
use crate::settings::store::Settings;

/// The slots, as a list of `[slug, last used]` or null for an empty one, in the bar's order.
pub const BAR: &str = "phone.bar";
pub const BAR_ROW: Setting = Setting {
    key: SettingKey::fixed(BAR),
    group: Cow::Borrowed("Layout"),
    name: Cow::Borrowed("Panels in the phone's bar"),
    description: Cow::Borrowed(
        "The panels between Chat and All, each with when it was last opened; unset, the defaults.",
    ),
    control: Control::Other(Cow::Borrowed("list of panels")),
    store: Store::App,
    default: None,
    value: None,
};

/// Slots between Chat and All: five to a bar, as an iOS tab bar has.
pub const SLOTS: usize = 3;
/// What a person driving Yi from a phone checks on every run, in places that never move.
pub const PINNED: [PaneKind; 2] = [PaneKind::Changes, PaneKind::Terminal];
/// The last slot before anything was opened: what went wrong.
const RECENT: PaneKind = PaneKind::Logs;

pub fn declare_bar(rows: &mut Vec<Setting>) {
    rows.push(BAR_ROW);
}

/// The panel in the last slot and when it was opened; the pinned slots are fixed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    recent: (PaneKind, u64),
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            recent: (RECENT, 0),
        }
    }
}

impl Bar {
    /// The bar the settings hold; the defaults while nothing was opened. A bar kept before the
    /// pins gives its last slot the panel it opened last that is not pinned.
    pub fn read(settings: &Settings) -> Self {
        let Some(SettingValue::Json(raw)) = settings.value(BAR) else {
            return Self::default();
        };
        let Ok(Value::Array(held)) = serde_json::from_str::<Value>(raw) else {
            return Self::default();
        };
        let kept = held.iter().filter_map(|item| {
            let kind = item.get(0)?.as_str().and_then(PaneKind::from_slug)?;
            Some((kind, item.get(1)?.as_u64()?))
        });
        let free = kept.filter(|(kind, _)| !PINNED.contains(kind));
        let recent = free.max_by_key(|(_, used)| *used);
        recent.map_or_else(Self::default, |recent| Self { recent })
    }

    /// A panel was opened: one not pinned, nor Chat, takes the last slot.
    pub fn used(&mut self, kind: PaneKind) {
        if kind == PaneKind::Chat || PINNED.contains(&kind) {
            return;
        }
        self.recent = (kind, self.recent.1.saturating_add(1));
    }

    /// The panel in each slot, left to right.
    pub fn kinds(&self) -> [Option<PaneKind>; SLOTS] {
        let [changes, terminal] = PINNED;
        [Some(changes), Some(terminal), Some(self.recent.0)]
    }

    /// The setting's value for this bar.
    pub fn value(&self) -> SettingValue {
        let (kind, used) = self.recent;
        let items = Value::Array(vec![serde_json::json!([kind.slug(), used])]);
        SettingValue::Json(Cow::Owned(items.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane::PaneKind::{Agents, Changes, Chat, Files, Logs, Terminal, Trace};

    /// Each row: the panels opened in order, then the slots the bar ends with.
    const SEQUENCES: &[(&[PaneKind], [Option<PaneKind>; SLOTS])] = &[
        (&[], [Some(Changes), Some(Terminal), Some(Logs)]),
        (&[Chat, Chat], [Some(Changes), Some(Terminal), Some(Logs)]),
        (&[Terminal], [Some(Changes), Some(Terminal), Some(Logs)]),
        (&[Files], [Some(Changes), Some(Terminal), Some(Files)]),
        (
            &[Files, Agents],
            [Some(Changes), Some(Terminal), Some(Agents)],
        ),
        (
            &[Files, Agents, Files, Trace, Changes],
            [Some(Changes), Some(Terminal), Some(Trace)],
        ),
    ];

    /// Dies with Changes or Terminal pushed out, or moved along, by a panel opened from All:
    /// they keep their places under a thumb, and only the last slot follows use.
    #[test]
    fn pinned_panels_keep_their_places_and_the_last_slot_follows_use() {
        for (opened, slots) in SEQUENCES {
            let mut bar = Bar::default();
            opened.iter().for_each(|kind| bar.used(*kind));
            assert_eq!(bar.kinds(), *slots, "after {opened:?}");
        }
    }

    /// Dies with the defaults back, or the last slot lost, after the value is read again; and
    /// with a bar kept before the pins drawn as it was kept.
    #[test]
    fn a_bar_reads_back_from_its_value_as_it_was() {
        let mut bar = Bar::default();
        [Files, Agents, Trace]
            .iter()
            .for_each(|kind| bar.used(*kind));
        let mut row = BAR_ROW;
        row.value = Some(bar.value());
        let settings = Settings { rows: vec![row] };
        assert_eq!(Bar::read(&settings), bar);
        let mut row = BAR_ROW;
        let kept = r#"[["trace",6],["changes",5],["files",4]]"#;
        row.value = Some(SettingValue::Json(Cow::Borrowed(kept)));
        let settings = Settings { rows: vec![row] };
        let kinds = [Some(Changes), Some(Terminal), Some(Trace)];
        assert_eq!(Bar::read(&settings).kinds(), kinds);
    }
}
