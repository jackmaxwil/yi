//! The Plugins and MCP tabs: one row per program or server with the actions it offers, and a
//! field to add a server. A press that removes or starts something asks once, on the button.

use rune::{Autocapitalize, El, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text, text_input};
use yd_core::command::table::{Route, Run};
use yd_core::ids::PaneId;
use yd_core::msg::Msg;
use yd_core::reduce::step::commands::{LOGIN, MANAGE_ACT};
use yd_core::tokens::Tokens;
use yd_core::wire::frame::Kept;
use yd_core::wire::manage::{ManageAction as Act, ManageKind, ManageRow, ManageState};
use yd_core::wire::request;
use yd_ui::a11y;
use yd_ui::kit::chip::{Chip, chip};
use yd_ui::kit::status::tag;
use yd_ui::theme::look::{BODY, LABEL, META, colour};
use yd_ui::theme::scale::{HIT, LINE_DIVIDER, SEMIBOLD, touch};
use yd_ui::win::{Win, dispatch};

use crate::far;

use super::act;
use super::state::{Part, Tab};

fn known(rows: &[Kept<ManageRow>], kind: &ManageKind) -> Vec<ManageRow> {
    rows.iter()
        .filter_map(|kept| match kept {
            Kept::Known(row) if row.kind == *kind => Some(row.clone()),
            Kept::Known(_) | Kept::Raw(_) => None,
        })
        .collect()
}

fn state_words(state: &ManageState) -> String {
    match state {
        ManageState::Installed => "installed".to_owned(),
        ManageState::Stale => "out of date".to_owned(),
        ManageState::OnPath => "on PATH, not pinned".to_owned(),
        ManageState::Missing => "not installed".to_owned(),
        ManageState::Unsupported => "not supported".to_owned(),
        ManageState::Live => "live".to_owned(),
        ManageState::Unauthorized => "login needed".to_owned(),
        ManageState::Expired => "login expired".to_owned(),
        ManageState::Disconnected => "disconnected".to_owned(),
        ManageState::Disabled => "disabled".to_owned(),
        ManageState::Unknown => "not checked".to_owned(),
        ManageState::Other(other) => other.clone(),
    }
}

fn label(action: &Act) -> &'static str {
    match action {
        Act::Add => "Add",
        Act::Install => "Install",
        Act::Update => "Update",
        Act::Remove => "Remove",
        Act::Enable => "Enable",
        Act::Disable => "Disable",
        Act::Probe => "Check",
        Act::Restart => "Restart",
        Act::Login => "Log in",
        Act::Logout => "Log out",
        Act::OpenFile => "Open file",
        Act::Other(_) => "Do",
    }
}

fn asks_first(row: &ManageRow, action: &Act) -> bool {
    let starts = match row.kind {
        ManageKind::Plugin => matches!(action, Act::Install | Act::Update),
        ManageKind::Mcp => matches!(action, Act::Probe | Act::Restart),
        ManageKind::Provider | ManageKind::Other(_) => false,
    };
    *action == Act::Remove || (starts && row.needs.is_some()) || browses(row, action)
}

/// What the second press on Log in does, and on which machine.
pub(super) fn browser(id: &str, host: &str) -> String {
    format!(
        "{id} signs you in on a page in the browser of {host}, where Yi runs. Press Confirm to open it there."
    )
}

/// Whether the press opens a page in the browser of the machine Yi runs on.
fn browses(row: &ManageRow, action: &Act) -> bool {
    row.kind == ManageKind::Mcp && *action == Act::Login
}

fn token(row: &ManageRow, action: &Act) -> String {
    format!("{:?}/{}/{:?}", row.kind, row.id, action)
}

fn send(win: &mut Win, row: &ManageRow, action: &Act, target: Option<&str>) {
    let text = request::ext_act_text(&row.kind, &row.id, action, target);
    let run = Run {
        text: Some(text),
        ..Run::new(MANAGE_ACT)
    };
    dispatch(win, Msg::Command(Route::Wire, run));
}

fn press(win: &mut Win, pane: PaneId, row: &ManageRow, action: &Act) {
    let asked = token(row, action);
    let confirmed = win
        .hub
        .try_borrow()
        .ok()
        .and_then(|hub| {
            hub.panes
                .get::<super::state::State>(Some(pane))
                .map(|s| s.confirm.clone())
        })
        .flatten();
    if asks_first(row, action) && confirmed.as_deref() != Some(asked.as_str()) {
        let hub = win.hub.try_borrow().ok();
        let says = hub
            .filter(|_| browses(row, action))
            .map(|hub| browser(&row.id, far::place(&hub.model)));
        act::with_state(win, pane, |state| {
            (state.confirm, state.problem) = (Some(asked), says);
        });
        return;
    }
    act::with_state(win, pane, |state| {
        (state.confirm, state.problem) = (None, None);
    });
    if row.kind == ManageKind::Provider && *action == Act::Login && row.editable {
        let key = act::field(win, pane, Part::Add).text.clone();
        if key.trim().is_empty() {
            act::with_state(win, pane, |state| {
                state.problem = Some("paste a key, then Log in".to_owned());
            });
            return;
        }
        act::field(win, pane, Part::Add).clear();
        let text = request::login_text(&row.id, &key);
        let run = Run {
            text: Some(text),
            ..Run::new(LOGIN)
        };
        dispatch(win, Msg::Command(Route::Wire, run));
        return;
    }
    send(win, row, action, None);
}

/// What the field that adds a server asks for.
const SERVER: &str = "A name, a space, then its web address or command";

fn submit(win: &mut Win, pane: PaneId) {
    let words = act::field(win, pane, Part::Add).text.clone();
    let Some((name, target)) = words.trim().split_once(char::is_whitespace) else {
        act::with_state(win, pane, |state| {
            state.problem = Some(SERVER.to_owned());
        });
        return;
    };
    let seed = ManageRow {
        kind: ManageKind::Mcp,
        id: name.to_owned(),
        state: ManageState::Unknown,
        applies: yd_core::wire::Applies::Live,
        actions: Vec::new(),
        version: None,
        summary: String::new(),
        source: String::new(),
        needs: None,
        transport: None,
        target: None,
        tools: None,
        editable: true,
    };
    let target = target.trim();
    let plain = target.contains("://") && !target.contains(' ') && !target.starts_with('{');
    let asked = format!("add/{name}/{target}");
    let confirmed = win
        .hub
        .try_borrow()
        .ok()
        .and_then(|hub| {
            hub.panes
                .get::<super::state::State>(Some(pane))
                .map(|s| s.confirm.clone())
        })
        .flatten();
    if !plain && confirmed.as_deref() != Some(asked.as_str()) {
        let hub = win.hub.try_borrow().ok();
        let says = hub.map(|hub| {
            let place = far::place(&hub.model);
            format!("Adding {name} starts `{target}` on {place}. Press Add again to confirm.")
        });
        act::with_state(win, pane, |state| {
            (state.confirm, state.problem) = (Some(asked), says);
        });
        return;
    }
    act::with_state(win, pane, |state| {
        state.confirm = None;
        state.problem = None;
    });
    act::field(win, pane, Part::Add).clear();
    send(win, &seed, &Act::Add, Some(target));
}

fn button(
    tokens: &Tokens,
    key: String,
    words: &str,
    warn: bool,
    go: impl Fn(&mut Win) + 'static,
) -> El {
    let look = if warn { Chip::Pill } else { Chip::Plain };
    chip(tokens, look, words, None, false)
        .key(key)
        .h(HIT.of(tokens).max(19.0))
        .on_press(move |win: &mut Win| go(win))
}

fn one(look: &Look<'_>, item: &ManageRow, first: bool) -> El {
    let (tokens, pane) = (look.tokens, look.pane);
    let name = rune::TextStyle {
        weight: SEMIBOLD,
        ..BODY
    };
    let detail = [
        item.summary.as_str(),
        item.target.as_deref().unwrap_or(item.source.as_str()),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    let mut words =
        if item.kind == ManageKind::Provider && matches!(item.state, ManageState::Missing) {
            "missing".to_owned()
        } else {
            state_words(&item.state)
        };
    if let Some(version) = &item.version {
        words = format!("{words} {version}");
    }
    if let Some(tools) = item.tools {
        words = format!("{words} · {tools} tools");
    }
    let buttons: Vec<El> = item
        .actions
        .iter()
        // A phone is a paired device, and its host opens no file on its own screen for one.
        .filter(|action| **action != Act::OpenFile || !touch(tokens))
        .map(|action| {
            let asked = token(item, action);
            let confirming = look.confirm == Some(asked.as_str());
            let words = if confirming {
                "Confirm".to_owned()
            } else {
                label(action).to_owned()
            };
            let (copy, action) = (item.clone(), action.clone());
            button(
                tokens,
                format!("{}.{}.{:?}", look.key, item.id, action),
                &words,
                confirming,
                move |win: &mut Win| press(win, pane, &copy, &action),
            )
        })
        .collect();
    let lines = col()
        .min_w(0.0)
        .gap(2.0)
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(text(item.id.clone()).font(name).color(colour(tokens.fg)))
                .children(item.needs.as_deref().map(|needs| tag(tokens, needs, true))),
        )
        .child(text(words).font(LABEL).color(colour(tokens.dim)).truncate())
        .child(
            text(detail)
                .font(META)
                .color(colour(tokens.faint))
                .truncate(),
        );
    row()
        .key(format!("{}.row.{}", look.key, item.id))
        .w_full()
        .min_h(56.0)
        .px(12.0)
        .py(6.0)
        .gap(12.0)
        .center_y()
        .border_sides(
            [if first { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0],
            colour(LINE_DIVIDER.of(tokens)),
        )
        .child(match look.phone {
            // Beside its buttons a phone's row had room for a letter or two of its words.
            true => col()
                .w_full()
                .gap(6.0)
                .child(lines.w_full())
                .child(row().w_full().gap(6.0).flex_wrap().children(buttons)),
            false => row()
                .grow(1.0)
                .min_w(0.0)
                .gap(12.0)
                .center_y()
                .child(lines.grow(1.0))
                .child(row().gap(4.0).children(buttons)),
        })
}

pub struct Look<'a> {
    pub pane: PaneId,
    pub key: &'a str,
    pub tokens: &'a Tokens,
    pub confirm: Option<&'a str>,
    pub phone: bool,
}

pub struct Drawn<'a> {
    pub look: Look<'a>,
    pub tab: Tab,
    pub rows: &'a [Kept<ManageRow>],
    pub add: &'a rune::TextEdit,
    pub problem: Option<&'a str>,
    pub loading: bool,
}

pub fn view(d: &Drawn<'_>) -> El {
    let tokens = d.look.tokens;
    let kind = if d.tab == Tab::Mcp {
        ManageKind::Mcp
    } else if d.tab == Tab::Providers {
        ManageKind::Provider
    } else {
        ManageKind::Plugin
    };
    let shown = known(d.rows, &kind);
    let pane = d.look.pane;
    let add = (d.tab == Tab::Mcp || d.tab == Tab::Providers).then(|| {
        let hint = if d.tab == Tab::Providers {
            "Paste a key, then Log in"
        } else {
            SERVER
        };
        let field = text_input(d.add, LABEL)
            .single_line()
            .key(format!("{}.add.input", d.look.key))
            .grow(1.0)
            .min_w(0.0)
            .color(colour(tokens.fg))
            .placeholder(hint, colour(tokens.faint))
            .label(hint)
            .caret(colour(tokens.accent), a11y::selection(tokens))
            .autocapitalize(Autocapitalize::None)
            .autocorrect(false)
            .on_edit(move |win: &mut Win| act::edit(win, pane, Part::Add))
            .on_input_key(move |win: &mut Win, event: &KeyEvent, _: &mut Tx| {
                let go = event.key == Key::Enter;
                if go {
                    let providers = win
                        .hub
                        .try_borrow()
                        .ok()
                        .and_then(|hub| {
                            hub.panes
                                .get::<super::state::State>(Some(pane))
                                .map(|state| state.tab == Tab::Providers)
                        })
                        .unwrap_or(false);
                    if !providers {
                        submit(win, pane);
                    }
                }
                go
            });
        let field = if d.tab == Tab::Providers {
            field.secure()
        } else {
            field
        };
        row()
            .w_full()
            .px(12.0)
            .py(6.0)
            .h(HIT.of(tokens).max(34.0))
            .gap(6.0)
            .center_y()
            .child(field)
            .children((d.tab == Tab::Mcp).then(|| {
                let key = format!("{}.add.go", d.look.key);
                button(tokens, key, "Add", false, move |win: &mut Win| {
                    submit(win, pane);
                })
            }))
    });
    let note = d
        .problem
        .map(|why| text(why.to_owned()).font(LABEL).color(colour(tokens.need)))
        .or_else(|| {
            let words = if d.loading {
                "Asking Yi…"
            } else if shown.is_empty() {
                if d.tab == Tab::Mcp {
                    "No servers listed. MCP may be off: turn mcp.enabled on in Tools."
                } else {
                    "Nothing here."
                }
            } else {
                return None;
            };
            Some(text(words.to_owned()).font(LABEL).color(colour(tokens.dim)))
        });
    let rows: Vec<El> = shown
        .iter()
        .enumerate()
        .map(|(index, item)| one(&d.look, item, index == 0))
        .collect();
    col()
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .children(add)
        .children(note.map(|note| {
            let note = note.grow(1.0).min_w(0.0).wrap();
            row().w_full().px(12.0).py(6.0).child(note)
        }))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .children(rows),
        )
        .child(el().h(0.0))
}
