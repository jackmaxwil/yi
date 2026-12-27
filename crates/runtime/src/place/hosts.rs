//! The machines a box may start on: the config's `hosts`, and which one new boxes default to.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde_json::Value;
use yi_session::SharedSession;
use yi_types::entry::Entry;

use crate::node::LOCAL_HOST;

pub(crate) type Store = std::sync::Arc<dyn Fn() -> Option<SharedSession> + Send + Sync>;

static HOSTS: OnceLock<BTreeMap<String, String>> = OnceLock::new();

/// Invariant: the default host is the session's last entry of this custom type, never process
/// state, so `/host` in one session of a worker leaves the others alone and survives a reopen.
const HOST_ENTRY: &str = "box_host";

/// The config's `hosts`, once per process: a name to the destination `ssh` takes.
pub fn configure_hosts(hosts: BTreeMap<String, String>) {
    let _first_wins = HOSTS.set(hosts);
}

/// The configured hosts, each name with its `ssh` destination, in name order.
pub(super) fn configured() -> Vec<(String, String)> {
    let hosts = HOSTS.get().into_iter().flatten();
    hosts
        .map(|(name, dest)| (name.clone(), dest.clone()))
        .collect()
}

fn names() -> Vec<&'static str> {
    HOSTS
        .get()
        .map_or_else(Vec::new, |hosts| hosts.keys().map(String::as_str).collect())
}

pub(super) fn host_ssh(name: &str) -> Result<String, String> {
    let found = HOSTS.get().and_then(|hosts| hosts.get(name).cloned());
    found.ok_or_else(|| {
        let known = names();
        format!(
            "place: no host named {name:?} in the `hosts` config (known: {}); add {{\"{name}\": {{\"ssh\": \"user@machine\"}}}} to config.json",
            if known.is_empty() { "none".to_owned() } else { known.join(", ") }
        )
    })
}

/// Where a box starts when its request names no host: the session's last `/host`, else here.
pub(super) fn default_host(store: Option<&SharedSession>) -> String {
    let chosen = store.and_then(|store| {
        let session = yi_session::lock_session(store);
        let chosen = session.entries().filter_map(|entry| match entry {
            Entry::Custom {
                custom_type,
                data: Some(Value::String(name)),
                ..
            } if custom_type == HOST_ENTRY => Some(name.clone()),
            _ => None,
        });
        chosen.last()
    });
    chosen.unwrap_or_else(|| LOCAL_HOST.to_owned())
}

fn choose(store: Option<&SharedSession>, name: &str) -> Result<(), String> {
    if name != LOCAL_HOST {
        host_ssh(name)?;
    }
    let store = store.ok_or("place: this session keeps no ledger to hold a default host")?;
    let name = Some(Value::String(name.to_owned()));
    yi_session::lock_session(store)
        .append_custom("main", HOST_ENTRY, name)
        .map(drop)
        .map_err(|error| format!("place: the session did not keep the choice: {error}"))
}

fn listing(store: Option<&SharedSession>) -> String {
    let (default, hosts) = (default_host(store), HOSTS.get());
    let row = |name: &str, how: String| {
        let mark = if name == default {
            "  <- new boxes start here"
        } else {
            ""
        };
        format!("  {name:<12} {how}{mark}")
    };
    let local = match yi_tools::host_command("boxlite", std::path::Path::new(".")) {
        Ok(_) => "this machine: boxlite found",
        Err(_) => "this machine: boxlite not on PATH (curl -fsSL https://sh.boxlite.ai | sh)",
    };
    let mut rows = vec![row(LOCAL_HOST, local.to_owned())];
    rows.extend(
        hosts
            .into_iter()
            .flatten()
            .map(|(name, dest)| row(name, format!("over ssh: {dest}"))),
    );
    if hosts.is_none_or(BTreeMap::is_empty) {
        rows.push("  no remote hosts: add {\"build1\": {\"ssh\": \"user@machine\"}} under `hosts` in config.json".to_owned());
    }
    rows.join("\n")
}

/// `/host <name>` without the listing: the note it leaves, or None when no name was given.
pub fn switch(session: &crate::AgentSession, args: &str) -> Option<String> {
    let name = args.trim();
    (!name.is_empty()).then(|| match choose(session.store().as_ref(), name) {
        Ok(()) => format!("new boxes start on {name}"),
        Err(why) => why.trim_start_matches("place: ").to_owned(),
    })
}

/// `/host` lists where boxes can start; `/host <name>` picks the machine this session's new boxes
/// start on. A request that names its own host (`on=`) is not changed by it.
pub(crate) fn verb(session: &crate::AgentSession, args: &str) -> String {
    let store = session.store();
    match args.trim() {
        "" => format!("/host\n{}", listing(store.as_ref())),
        name => match choose(store.as_ref(), name) {
            Ok(()) => format!(
                "/host: new boxes start on {name}\n{}",
                listing(store.as_ref())
            ),
            Err(why) => format!("/host: {}", why.trim_start_matches("place: ")),
        },
    }
}

#[cfg(test)]
mod tests {
    use yi_session::SessionRepo;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn hosts() {
        configure_hosts(BTreeMap::from([(
            "build1".to_owned(),
            "me@build1".to_owned(),
        )]));
    }

    fn session(id: &str) -> SharedSession {
        let metadata = yi_session::SessionMetadata {
            id: id.to_owned(),
            created_at: 0,
            parent_session_id: None,
            name: None,
        };
        std::sync::Arc::new(std::sync::Mutex::new(yi_session::SessionStore::in_memory(
            metadata,
        )))
    }

    /// Dies with the default host held per process: `/host build1` in one session of a worker
    /// moved every other session's new boxes to build1.
    #[test]
    fn two_sessions_of_one_worker_each_keep_their_own_default_host() -> TestResult {
        hosts();
        let (one, two) = (session("one"), session("two"));
        choose(Some(&one), "build1")?;
        assert_eq!(default_host(Some(&one)), "build1");
        assert_eq!(default_host(Some(&two)), LOCAL_HOST);
        choose(Some(&two), "build1")?;
        choose(Some(&one), LOCAL_HOST)?;
        assert_eq!(default_host(Some(&one)), LOCAL_HOST);
        assert_eq!(default_host(Some(&two)), "build1");
        Ok(())
    }

    #[test]
    fn a_reopened_session_starts_its_boxes_where_it_last_chose() -> TestResult {
        hosts();
        let dir = std::env::temp_dir().join(format!("yi-host-reopen-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let mut repo = yi_session::JsonlRepo::new(dir.clone(), "/work");
        let store = repo.create(yi_session::CreateOptions::default())?;
        choose(Some(&store), "build1")?;
        let id = yi_session::lock_session(&store).metadata().id.clone();
        drop(store);
        let reopened = repo.open(&id)?;
        let chosen = default_host(Some(&reopened));
        std::fs::remove_dir_all(&dir)?;
        assert_eq!(chosen, "build1");
        Ok(())
    }

    #[test]
    fn choosing_an_unknown_host_changes_nothing_and_names_the_known_ones() {
        hosts();
        let one = session("one");
        let why = choose(Some(&one), "nowhere").err().unwrap_or_default();
        assert!(
            why.contains("no host named \"nowhere\"") && why.contains("build1"),
            "{why}"
        );
        assert_eq!(default_host(Some(&one)), LOCAL_HOST);
    }

    #[test]
    fn the_listing_names_local_and_each_host_with_its_destination() {
        hosts();
        let listed = listing(None);
        assert!(listed.starts_with("  local"), "{listed}");
        assert!(
            listed.contains("build1") && listed.contains("over ssh: me@build1"),
            "{listed}"
        );
        assert!(listed.contains("<- new boxes start here"), "{listed}");
    }
}
