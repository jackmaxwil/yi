//! What the pane keeps between draws: the group and page in front, and the row being edited.

use yd_core::ids::SettingKey;
use yd_core::settings::schema::{Setting, SettingValue};
use yd_core::settings::store::browse;
use yd_core::wire::manage::ManageRow;
use yd_core::wire::request::RequestId;

/// What the list at the left puts in front: a group, every setting, the ones that differ, or a
/// page that is no group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Group,
    All,
    Changed,
    Plugins,
    Mcp,
    Providers,
    Update,
}

impl Tab {
    /// The word its row reads; none for a group, which has its own name.
    pub const fn title(self) -> &'static str {
        match self {
            Tab::All => "All",
            Tab::Changed => "Changed",
            // The app has a group of settings named Plugins, for its own.
            Tab::Plugins => "Extensions",
            Tab::Mcp => "MCP",
            Tab::Providers => "Providers",
            Tab::Update => "Update",
            Tab::Group => "",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct State {
    pub group: Option<String>,
    pub tab: Tab,
    /// The text, number or colour row being typed into.
    pub editing: Option<SettingKey>,
    /// What the open list's or table's field opened with; none for any other row.
    pub opened: Option<String>,
    /// The table as it was when its words were typed: over another they are not saved unasked.
    pub base: Option<SettingValue>,
    /// Words typed for a list or a table and left there unsaved, for when it is opened again.
    pub kept: Vec<Words>,
    /// Words sent, until Yi answers: it may refuse them, and they are then given back.
    pub sent: Vec<(RequestId, Words)>,
    /// The search box's words; the window's own field holds them while it has the keyboard.
    pub search: String,
    /// Why the last change could not be kept, said under the rows.
    pub problem: Option<String>,
    /// Where a login's page opened, when that is not this screen, while its row is as it was.
    pub opens: Option<(String, ManageRow)>,
    /// The press that puts many defaults back waits for its second.
    pub sure: bool,
}

/// What was typed for a list or a table.
#[derive(Debug, Clone, PartialEq)]
pub struct Words {
    pub key: SettingKey,
    pub typed: String,
    pub base: Option<SettingValue>,
}

impl State {
    /// The name of what is in front of the list of groups; none while that list is.
    pub fn open(&self) -> Option<&str> {
        match self.tab {
            Tab::Group => self.group.as_deref(),
            tab => Some(tab.title()),
        }
    }

    /// The group in front: the one picked if it is still listed, else the first.
    pub fn group_in<'a>(&'a self, rows: &'a [Setting]) -> Option<String> {
        let groups = browse::groups(rows);
        let picked = self
            .group
            .as_ref()
            .filter(|name| groups.iter().any(|g| &g.name == *name));
        picked.or(groups.first().map(|g| &g.name)).cloned()
    }

    /// The settings the middle column lists: every match of a search, else the tab's.
    pub fn shown<'a>(&self, rows: &'a [Setting]) -> Vec<&'a Setting> {
        if !self.search.trim().is_empty() {
            return browse::search(rows, &self.search);
        }
        match self.tab {
            Tab::All | Tab::Plugins | Tab::Mcp | Tab::Providers | Tab::Update => {
                rows.iter().collect()
            }
            Tab::Changed => rows.iter().filter(|row| row.changed()).collect(),
            Tab::Group => {
                let group = self.group_in(rows);
                rows.iter()
                    .filter(|row| Some(row.group.to_string()) == group)
                    .collect()
            }
        }
    }
}

/// The pane's text fields, each under its own name in the window's field map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Search,
    Row,
    Add,
}

impl Part {
    pub const fn name(self) -> &'static str {
        match self {
            Part::Search => "search",
            Part::Row => "row",
            Part::Add => "add",
        }
    }
}
