//! What the Plugins and MCP tabs list and do: one row per pinned program and per MCP server,
//! and one action at a time on a row, answered with the rows as they are afterwards.

use std::path::Path;

use yi_types::manage::{ManageAction, ManageKind, ManageRow, ManageState};
use yi_types::settings::Applies;

use crate::mcp_page::{self, McpRow};
use crate::plugin::{self, PLUGINS, Plugin, Shape, State};

fn plugin_row(plugin: &Plugin, home: &Path) -> ManageRow {
    use ManageAction::{Install, Remove, Update};
    let (state, source, actions) = match plugin::state(plugin, home) {
        State::Installed(path) => (
            ManageState::Installed,
            path.display().to_string(),
            vec![Remove],
        ),
        State::Stale(_) => (ManageState::Stale, String::new(), vec![Update, Remove]),
        State::OnPath(path) => (
            ManageState::OnPath,
            path.display().to_string(),
            vec![Install],
        ),
        State::Missing => (ManageState::Missing, String::new(), vec![Install]),
        State::Unsupported => (ManageState::Unsupported, String::new(), Vec::new()),
    };
    ManageRow {
        kind: ManageKind::Plugin,
        id: plugin.name.to_owned(),
        state,
        applies: Applies::NextSession,
        actions,
        version: Some(plugin.version.to_owned()),
        summary: plugin.summary.to_owned(),
        source,
        needs: (plugin.shape == Shape::Host)
            .then(|| "drives this Mac or a browser: asks once per use".to_owned()),
        transport: None,
        target: None,
        tools: None,
        editable: false,
    }
}

/// Invariant: a row shows no credential, so a URL loses its userinfo and its query, which is
/// where a token rides.
pub fn safe_target(target: &str) -> String {
    let bare = target
        .split_once(['?', '#'])
        .map_or(target, |(head, _)| head);
    match bare.split_once("://") {
        Some((scheme, rest)) => {
            let rest = rest.split_once('@').map_or(rest, |(_, host)| host);
            format!("{scheme}://{rest}")
        }
        None => bare.to_owned(),
    }
}

fn owned_source(source: &str) -> bool {
    matches!(source, "~/.yi/mcp.json" | ".mcp.json")
}

fn mcp_row(server: &McpRow) -> ManageRow {
    use ManageAction::{Disable, Enable, Login, Logout, OpenFile, Probe, Remove, Restart};
    let state = match (server.enabled, server.state.as_deref()) {
        (false, _) => ManageState::Disabled,
        (true, Some("live")) => ManageState::Live,
        (true, Some("unauthorized")) => ManageState::Unauthorized,
        (true, Some("expired")) => ManageState::Expired,
        (true, Some("disconnected")) => ManageState::Disconnected,
        (true, _) => ManageState::Unknown,
    };
    let editable = owned_source(&server.source);
    let mut actions = vec![Probe, Restart, OpenFile];
    if editable {
        actions.push(if server.enabled { Disable } else { Enable });
        actions.push(Remove);
    }
    if server.is_http() {
        actions.extend([Login, Logout]);
    }
    ManageRow {
        kind: ManageKind::Mcp,
        id: server.name.clone(),
        state,
        applies: Applies::Live,
        actions,
        version: None,
        summary: String::new(),
        source: server.source.clone(),
        needs: (!server.is_http()).then(|| "starts a program on this machine".to_owned()),
        transport: Some(server.transport.clone()),
        target: Some(safe_target(&server.target)),
        tools: server.tools.and_then(|count| u64::try_from(count).ok()),
        editable,
    }
}

/// Plugin rows always; MCP rows when `mcp.enabled` is on and the listing answers.
pub fn list(home: &Path) -> Result<Vec<ManageRow>, String> {
    let mut rows: Vec<ManageRow> = PLUGINS.iter().map(|p| plugin_row(p, home)).collect();
    if mcp_page::enabled(home) {
        rows.extend(mcp_page::servers()?.iter().map(mcp_row));
    }
    rows.extend(provider_rows(home));
    Ok(rows)
}

fn provider_ids(home: &Path) -> Vec<String> {
    let mut ids = yi_ai::auth::login_ids();
    if let Some(providers) = crate::settings::user_config(home).and_then(|config| config.providers)
    {
        for (id, _) in providers.iter() {
            if !ids.iter().any(|known| known == id) {
                ids.push(id.to_owned());
            }
        }
    }
    ids.retain(|id| id != "faux");
    ids.sort();
    ids
}

fn provider_row(home: &Path, id: &str) -> ManageRow {
    use ManageAction::{Login, Logout};
    let env = yi_ai::auth::env_source(id);
    let stored = yi_ai::auth::stored_key(home, id).is_some();
    let paste = yi_ai::auth::paste_login(id);
    let (state, source, actions) = if let Some(name) = env {
        (
            ManageState::Other("already set".to_owned()),
            name,
            Vec::new(),
        )
    } else if stored {
        (
            ManageState::Other("already set".to_owned()),
            "login store".to_owned(),
            vec![Logout],
        )
    } else {
        (ManageState::Missing, String::new(), vec![Login])
    };
    let needs = if paste {
        None
    } else {
        Some(format!("OAuth: run yi login {id} on the host"))
    };
    ManageRow {
        kind: ManageKind::Provider,
        id: id.to_owned(),
        state,
        applies: Applies::Live,
        actions,
        version: None,
        summary: if stored || source_set(&source) {
            "already set".to_owned()
        } else {
            "missing".to_owned()
        },
        source,
        needs,
        transport: None,
        target: None,
        tools: None,
        editable: paste,
    }
}

fn source_set(source: &str) -> bool {
    !source.is_empty()
}

fn provider_rows(home: &Path) -> Vec<ManageRow> {
    provider_ids(home)
        .iter()
        .map(|id| provider_row(home, id))
        .collect()
}

pub fn paste(home: &Path, id: &str, key: &str) -> Result<Vec<ManageRow>, String> {
    yi_ai::auth::save_key_at(home, id, key)?;
    list(home)
}

fn provider_act(home: &Path, id: &str, action: &ManageAction) -> Result<(), String> {
    match action {
        ManageAction::Login => {
            if yi_ai::auth::paste_login(id) {
                Err(format!("{id} takes a pasted key"))
            } else {
                Err(format!(
                    "{id} is an OAuth login: run yi login {id} on this host, or yi login {id} --on <host> from another machine"
                ))
            }
        }
        ManageAction::Logout => yi_ai::auth::logout_at(home, id),
        other => Err(format!("a provider has no action {other:?}")),
    }
}

fn server_of(id: &str) -> Result<McpRow, String> {
    mcp_page::servers()?
        .into_iter()
        .find(|row| row.name == id)
        .ok_or_else(|| format!("no MCP server named {id}"))
}

fn plugin_act(home: &Path, id: &str, action: &ManageAction) -> Result<(), String> {
    let plugin = Plugin::named(id).ok_or_else(|| format!("no plugin named {id}"))?;
    match action {
        ManageAction::Install | ManageAction::Update => {
            plugin::add(plugin, home, plugin::fetch).map(|_| ())
        }
        ManageAction::Remove => plugin::remove(plugin, home).map(|_| ()),
        other => Err(format!("a plugin has no action {other:?}")),
    }
}

fn mcp_act(id: &str, action: &ManageAction) -> Result<(), String> {
    match action {
        ManageAction::Enable => mcp_page::command(&["enable", id]).map(|_| ()),
        ManageAction::Disable => mcp_page::command(&["disable", id]).map(|_| ()),
        ManageAction::Remove => mcp_page::command(&["remove", id]).map(|_| ()),
        ManageAction::Probe => mcp_page::probe(&server_of(id)?).map(|_| ()),
        ManageAction::Restart => {
            let session = server_of(id)?.session;
            mcp_page::command(&["restart", &format!("@{session}")]).map(|_| ())
        }
        ManageAction::Login => mcp_page::login(&server_of(id)?).map(|_| ()),
        ManageAction::Logout => {
            let server = server_of(id)?;
            mcp_page::command(&["logout", &server.target]).map(|_| ())
        }
        ManageAction::OpenFile => mcp_page::open_config(&server_of(id)?.path),
        other => Err(format!("an MCP server has no action {other:?}")),
    }
}

/// Runs one action, then answers with the rows as they now are. An action the row does not
/// offer is refused here, so a stale client cannot ask for what the row no longer allows.
pub fn act(
    home: &Path,
    kind: &ManageKind,
    id: &str,
    action: &ManageAction,
    target: Option<&str>,
) -> Result<Vec<ManageRow>, String> {
    if *action == ManageAction::Add {
        return add_server(home, kind, id, target);
    }
    let rows = list(home)?;
    let row = rows
        .iter()
        .find(|row| row.kind == *kind && row.id == id)
        .ok_or_else(|| format!("no {kind:?} row named {id}"))?;
    if !row.actions.contains(action) {
        return Err(format!("{id} offers no {action:?} right now"));
    }
    match kind {
        ManageKind::Plugin => plugin_act(home, id, action)?,
        ManageKind::Mcp => mcp_act(id, action)?,
        ManageKind::Provider => provider_act(home, id, action)?,
        ManageKind::Other(name) => return Err(format!("unknown kind {name}")),
    }
    list(home)
}

/// Writes `~/.yi/mcp.json` only: a project's `.mcp.json` is relative to a directory the daemon
/// does not share with the client, so the tabs never aim at it.
fn add_server(
    home: &Path,
    kind: &ManageKind,
    id: &str,
    target: Option<&str>,
) -> Result<Vec<ManageRow>, String> {
    if *kind != ManageKind::Mcp {
        return Err("only an MCP server is added by hand; a plugin is installed".to_owned());
    }
    if !mcp_page::enabled(home) {
        return Err("mcp.enabled is off: turn it on before adding a server".to_owned());
    }
    if !yi_types::mcp::valid_name(id) {
        return Err(format!(
            "{id:?} is not a server name: use letters, digits, - _ and ., not leading with . or -"
        ));
    }
    let target = target
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .ok_or("add names a server, then a URL, a command, or a JSON entry")?;
    mcp_page::add(id, target)?;
    list(home)
}

fn line(row: &ManageRow) -> String {
    let state = format!("{:?}", row.state).to_lowercase();
    let more = match (&row.version, row.tools) {
        (Some(version), _) => format!(" {version}"),
        (None, Some(tools)) => format!(" · {tools} tools"),
        (None, None) => String::new(),
    };
    format!("{} {state}{more}", row.id)
}

fn listing(rows: &[ManageRow], kind: &ManageKind) -> String {
    let shown: Vec<String> = rows
        .iter()
        .filter(|row| row.kind == *kind)
        .map(line)
        .collect();
    if shown.is_empty() {
        "nothing listed".to_owned()
    } else {
        shown.join("\n")
    }
}

/// `/plugins` and `/mcp` with arguments, for the solo TUI and a daemon chat: the words a person
/// types, run through [`act`], answered as one text. No argument opens a tab, which a host does.
pub fn verb(home: &Path, command: &str, args: &str) -> String {
    let (kind, tail) = match command {
        "plugins" => (
            ManageKind::Plugin,
            "list | add <name> | remove <name> | update [name]",
        ),
        _ => (
            ManageKind::Mcp,
            "list | add <name> <url|command> | remove|enable|disable|login|logout|probe|restart <name>",
        ),
    };
    let words: Vec<&str> = args.split_whitespace().collect();
    let usage = || format!("/{command} {tail}");
    let run = |name: &str, action: ManageAction, target: Option<&str>| match act(
        home, &kind, name, &action, target,
    ) {
        Ok(_) => format!("/{command}: {name} {action:?} done"),
        Err(why) => format!("/{command}: {why}"),
    };
    let action = |word: &str| match (word, &kind) {
        ("add", ManageKind::Plugin) | ("install", _) => Some(ManageAction::Install),
        ("update", _) => Some(ManageAction::Update),
        ("remove", _) => Some(ManageAction::Remove),
        ("enable", _) => Some(ManageAction::Enable),
        ("disable", _) => Some(ManageAction::Disable),
        ("probe", _) => Some(ManageAction::Probe),
        ("restart", _) => Some(ManageAction::Restart),
        ("login", _) => Some(ManageAction::Login),
        ("logout", _) => Some(ManageAction::Logout),
        _ => None,
    };
    match words.as_slice() {
        ["list"] => match list(home) {
            Ok(rows) => listing(&rows, &kind),
            Err(why) => format!("/{command}: {why}"),
        },
        ["add", name, target @ ..] if kind == ManageKind::Mcp && !target.is_empty() => {
            run(name, ManageAction::Add, Some(&target.join(" ")))
        }
        ["update"] if kind == ManageKind::Plugin => match list(home) {
            Ok(rows) => {
                let stale: Vec<String> = (rows.iter())
                    .filter(|row| row.kind == kind && row.state == ManageState::Stale)
                    .map(|row| row.id.clone())
                    .collect();
                if stale.is_empty() {
                    return "/plugins: nothing is out of date".to_owned();
                }
                stale
                    .iter()
                    .map(|name| run(name, ManageAction::Update, None))
                    .collect::<Vec<_>>()
                    .join("\n")
            }
            Err(why) => format!("/plugins: {why}"),
        },
        [word, name] => match action(word) {
            Some(act) => run(name, act, None),
            None => usage(),
        },
        _ => usage(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verb_with_no_words_or_an_unknown_one_prints_its_usage() {
        let home = Path::new("/nonexistent-yi-home");
        assert!(verb(home, "plugins", "frobnicate x").starts_with("/plugins list | add"));
        assert!(verb(home, "mcp", "add onlyname").contains("add <name> <url|command>"));
    }

    #[test]
    fn a_plugin_the_registry_lacks_is_refused_by_name() {
        let home = Path::new("/nonexistent-yi-home");
        assert!(verb(home, "plugins", "remove nope").contains("no Plugin row named nope"));
    }

    #[test]
    fn a_target_shows_no_credential() {
        assert_eq!(
            safe_target("https://user:pw@host.example/mcp?token=abc#x"),
            "https://host.example/mcp"
        );
        assert_eq!(safe_target("npx"), "npx");
    }

    #[test]
    fn only_the_two_files_yi_owns_are_editable() {
        assert!(owned_source("~/.yi/mcp.json"));
        assert!(owned_source(".mcp.json"));
        assert!(!owned_source(".cursor/mcp.json"));
        assert!(!owned_source(".vscode/mcp.json"));
    }

    #[test]
    fn a_stdio_server_row_names_what_it_starts_and_an_editor_file_offers_no_edit() {
        let server = McpRow {
            name: "x".into(),
            source: ".cursor/mcp.json".into(),
            path: ".cursor/mcp.json".into(),
            transport: "stdio".into(),
            target: "node".into(),
            enabled: true,
            session: "x".into(),
            state: Some("live".into()),
            tools: Some(2),
        };
        let row = mcp_row(&server);
        assert!(row.needs.is_some());
        assert!(!row.editable);
        assert!(!row.actions.contains(&ManageAction::Remove));
        assert!(!row.actions.contains(&ManageAction::Disable));
    }
}
