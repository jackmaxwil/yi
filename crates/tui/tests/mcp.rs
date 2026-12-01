use yi_tui::colors::{ColorTier, Theme};
use yi_tui::keymap::{KeyCodeValue, SingleKey};
use yi_tui::manage::ManagePage;
use yi_tui::popup::{BottomView, PopupResult};
use yi_types::manage::{ManageAction as Act, ManageKind, ManageRow, ManageState};
use yi_types::settings::Applies;

use crate::common::flat;

fn theme() -> Theme {
    Theme::new(ColorTier::TrueColor, true)
}

fn key(code: KeyCodeValue) -> SingleKey {
    SingleKey {
        code,
        ctrl: false,
        alt: false,
        shift: false,
    }
}

fn row(kind: ManageKind, id: &str, state: ManageState, actions: Vec<Act>) -> ManageRow {
    ManageRow {
        kind,
        id: id.to_owned(),
        state,
        applies: Applies::Live,
        actions,
        version: None,
        summary: String::new(),
        source: "~/.yi/mcp.json".to_owned(),
        needs: None,
        transport: None,
        target: Some("https://mcp.example/api".to_owned()),
        tools: None,
        editable: true,
    }
}

fn page(mcp: bool) -> ManagePage {
    let mut docs = row(
        ManageKind::Mcp,
        "docs",
        ManageState::Unauthorized,
        vec![Act::Probe, Act::Login, Act::Remove],
    );
    docs.tools = None;
    let mut files = row(
        ManageKind::Mcp,
        "files",
        ManageState::Live,
        vec![Act::Probe, Act::Disable, Act::Remove],
    );
    files.tools = Some(7);
    let mut ripwire = row(
        ManageKind::Plugin,
        "ripwire",
        ManageState::Missing,
        vec![Act::Install],
    );
    ripwire.version = Some("0.6.5".to_owned());
    let mut desktop = row(
        ManageKind::Plugin,
        "agent-desktop",
        ManageState::Installed,
        vec![Act::Remove],
    );
    desktop.needs = Some("drives this Mac".to_owned());
    ManagePage::from_rows(None, mcp, Some(vec![files, docs, ripwire, desktop]))
}

fn rows(page: &ManagePage, width: usize) -> Vec<String> {
    flat(&page.lines(width, &theme()))
}

#[test]
fn the_mcp_tab_lists_servers_with_state_tools_and_the_selected_rows_source() {
    let joined = rows(&page(true), 110).join("\n");
    assert!(
        joined.contains("files") && joined.contains("live · 7 tools"),
        "{joined}"
    );
    assert!(
        joined.contains("docs") && joined.contains("login needed"),
        "{joined}"
    );
    assert!(!joined.contains("ripwire"), "{joined}");
    assert!(joined.contains("https://mcp.example/api"), "{joined}");
}

#[test]
fn the_plugins_tab_lists_programs_and_left_right_switches_tabs() {
    let mut page = page(false);
    let joined = rows(&page, 110).join("\n");
    assert!(
        joined.contains("ripwire") && joined.contains("not installed 0.6.5"),
        "{joined}"
    );
    assert!(!joined.contains("docs"), "{joined}");
    page.handle_key(&key(KeyCodeValue::Right));
    let joined = rows(&page, 110).join("\n");
    assert!(
        joined.contains("docs") && !joined.contains("ripwire"),
        "{joined}"
    );
}

#[test]
fn removing_a_plugin_asks_first_and_any_other_key_cancels() {
    let mut page = page(false);
    page.handle_key(&key(KeyCodeValue::Down));
    page.handle_key(&key(KeyCodeValue::Char('x')));
    let asking = rows(&page, 120).join("\n");
    assert!(asking.contains("remove agent-desktop?"), "{asking}");
    assert!(asking.contains("drives this Mac"), "{asking}");
    page.handle_key(&key(KeyCodeValue::Char('n')));
    assert!(!page.is_busy(), "a cancelled prompt started work");
}

#[test]
fn an_action_the_row_does_not_offer_is_named() {
    let mut page = page(true);
    page.handle_key(&key(KeyCodeValue::Char('L')));
    let joined = rows(&page, 100).join("\n");
    assert!(
        joined.contains("files offers no log out of right now"),
        "{joined}"
    );
}

#[test]
fn escape_closes_and_a_long_row_stays_inside_the_width() {
    let mut page = page(true);
    for line in rows(&page, 50) {
        assert!(line.chars().count() <= 50, "{line}");
    }
    assert!(matches!(
        page.handle_key(&key(KeyCodeValue::Esc)),
        PopupResult::Close
    ));
}

#[test]
fn adding_a_server_opens_the_walkthrough_and_a_command_review_warns_before_anything_runs() {
    let mut page = page(true);
    page.handle_key(&key(KeyCodeValue::Char('a')));
    let first = rows(&page, 120).join("\n");
    assert!(
        first.contains("step 1 of 4") && first.contains("A web address"),
        "{first}"
    );
    page.handle_key(&key(KeyCodeValue::Char('2')));
    for ch in "npx -y srv".chars() {
        page.handle_key(&key(if ch == ' ' {
            KeyCodeValue::Space
        } else {
            KeyCodeValue::Char(ch)
        }));
    }
    page.handle_key(&key(KeyCodeValue::Enter));
    page.handle_key(&key(KeyCodeValue::Enter));
    let review = rows(&page, 120).join("\n");
    assert!(
        review.contains("Starts on this computer: npx -y srv"),
        "{review}"
    );
    assert!(
        !page.is_busy(),
        "nothing is written before the review is accepted"
    );
}
