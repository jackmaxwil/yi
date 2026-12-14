//! The phone bar's middle slots: the panels opened from it or from All most lately, each kept
//! in its slot while it stays among them, so the bar does not reshuffle under a thumb.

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
/// Before anything was opened: what a person driving Yi from a phone checks on a run, what it
/// changed, what it ran and what went wrong. The later a default, the sooner it gives way.
pub const DEFAULTS: [PaneKind; SLOTS] = [PaneKind::Changes, PaneKind::Terminal, PaneKind::Logs];

pub fn declare_bar(rows: &mut Vec<Setting>) {
    rows.push(BAR_ROW);
}

/// Each slot's panel and when it was last opened, counted up from the defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    slots: [Option<(PaneKind, u64)>; SLOTS],
}

impl Default for Bar {
    fn default() -> Self {
        let mut slots = [None; SLOTS];
        let stamps = (1..=SLOTS as u64).rev();
        for ((slot, kind), used) in slots.iter_mut().zip(DEFAULTS).zip(stamps) {
            *slot = Some((kind, used));
        }
        Self { slots }
    }
}

impl Bar {
    /// The bar the settings hold; the defaults while nothing was opened.
    pub fn read(settings: &Settings) -> Self {
        let Some(SettingValue::Json(raw)) = settings.value(BAR) else {
            return Self::default();
        };
        let Ok(Value::Array(held)) = serde_json::from_str::<Value>(raw) else {
            return Self::default();
        };
        let mut slots = [None; SLOTS];
        for (slot, item) in slots.iter_mut().zip(&held) {
            let kind = item
                .get(0)
                .and_then(Value::as_str)
                .and_then(PaneKind::from_slug);
            let used = item.get(1).and_then(Value::as_u64);
            *slot = kind.zip(used);
        }
        Self { slots }
    }

    /// A panel was opened. One held keeps its slot; a new one takes an empty slot, else the
    /// slot used longest ago, in place, so the others never move. Chat has its own button.
    pub fn used(&mut self, kind: PaneKind) {
        self.used_where(kind, |_| true);
    }

    /// [`Bar::used`] where only the panels `offered` says draw a button: a slot whose panel
    /// draws none is taken before one the person can see, the one used longest ago first.
    pub fn used_where(&mut self, kind: PaneKind, offered: impl Fn(PaneKind) -> bool) {
        if kind == PaneKind::Chat {
            return;
        }
        let stamp = |slot: &Option<(PaneKind, u64)>| slot.map_or(0, |(_, used)| used);
        let now = self
            .slots
            .iter()
            .map(stamp)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let held = self
            .slots
            .iter()
            .position(|slot| slot.is_some_and(|(held, _)| held == kind));
        let seen = |slot: &Option<(PaneKind, u64)>| match slot {
            Some((held, used)) => (offered(*held), *used),
            None => (false, 0),
        };
        // An empty slot counts as used at zero, before any panel, and the first of equals wins.
        let oldest = (0..).zip(&self.slots).min_by_key(|(_, slot)| seen(slot));
        let at = held.or(oldest.map(|(at, _)| at));
        if let Some(slot) = at.and_then(|at| self.slots.get_mut(at)) {
            *slot = Some((kind, now));
        }
    }

    /// The panel in each slot, left to right.
    pub fn kinds(&self) -> [Option<PaneKind>; SLOTS] {
        self.slots.map(|slot| slot.map(|(kind, _)| kind))
    }

    /// The setting's value for this bar.
    pub fn value(&self) -> SettingValue {
        let item = |slot: &Option<(PaneKind, u64)>| match slot {
            Some((kind, used)) => serde_json::json!([kind.slug(), used]),
            None => Value::Null,
        };
        let items: Vec<Value> = self.slots.iter().map(item).collect();
        SettingValue::Json(Cow::Owned(Value::Array(items).to_string()))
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
        (&[Files, Agents], [Some(Changes), Some(Agents), Some(Files)]),
        (
            &[Files, Agents, Trace],
            [Some(Trace), Some(Agents), Some(Files)],
        ),
        (
            &[Files, Agents, Files, Trace, Changes],
            [Some(Trace), Some(Changes), Some(Files)],
        ),
    ];

    /// Dies with Files moved along when a fourth panel shifts the bar instead of taking the slot
    /// used longest ago, and with a default kept over a panel the person opened.
    #[test]
    fn a_panel_keeps_its_slot_and_a_new_one_takes_the_one_used_longest_ago() {
        for (opened, slots) in SEQUENCES {
            let mut bar = Bar::default();
            opened.iter().for_each(|kind| bar.used(*kind));
            assert_eq!(bar.kinds(), *slots, "after {opened:?}");
        }
    }

    /// Dies with Terminal, which the host offers, given up for a Changes it does not.
    #[test]
    fn a_slot_whose_panel_draws_no_button_is_taken_first() {
        let mut bar = Bar::default();
        let offered = |kind: PaneKind| kind != Changes && kind != Logs;
        bar.used_where(Agents, offered);
        bar.used_where(Trace, offered);
        assert_eq!(bar.kinds(), [Some(Trace), Some(Terminal), Some(Agents)]);
    }

    /// Dies with the defaults back, or the slots in another order, after the value is read again.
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
        let mut again = Bar::read(&settings);
        again.used(Changes);
        assert_eq!(again.kinds(), [Some(Trace), Some(Agents), Some(Changes)]);
    }
}
