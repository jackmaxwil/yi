//! The machines a box may start on: the config's `hosts`, and which one new boxes default to.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

use crate::node::LOCAL_HOST;

static HOSTS: OnceLock<BTreeMap<String, String>> = OnceLock::new();
static DEFAULT: Mutex<Option<String>> = Mutex::new(None);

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

/// Where a box starts when its request names no host: what `/host` chose, else this machine.
pub(super) fn default_host() -> String {
    let chosen = DEFAULT.lock().ok().and_then(|chosen| chosen.clone());
    chosen.unwrap_or_else(|| LOCAL_HOST.to_owned())
}

fn choose_in(slot: &Mutex<Option<String>>, name: &str) -> Result<(), String> {
    if name != LOCAL_HOST {
        host_ssh(name)?;
    }
    let mut chosen = slot
        .lock()
        .map_err(|_| "place: a lock was poisoned".to_owned())?;
    *chosen = (name != LOCAL_HOST).then(|| name.to_owned());
    Ok(())
}

fn listing() -> String {
    let (default, hosts) = (default_host(), HOSTS.get());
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
pub fn switch(args: &str) -> Option<String> {
    let name = args.trim();
    (!name.is_empty()).then(|| match choose_in(&DEFAULT, name) {
        Ok(()) => format!("new boxes start on {name}"),
        Err(why) => why.trim_start_matches("place: ").to_owned(),
    })
}

/// `/host` lists where boxes can start; `/host <name>` picks the machine new boxes start on, for
/// this process only. A request that names its own host (`on=`) is not changed by it.
pub(crate) fn verb(args: &str) -> String {
    match args.trim() {
        "" => format!("/host\n{}", listing()),
        name => match choose_in(&DEFAULT, name) {
            Ok(()) => format!("/host: new boxes start on {name}\n{}", listing()),
            Err(why) => format!("/host: {}", why.trim_start_matches("place: ")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hosts() {
        configure_hosts(BTreeMap::from([(
            "build1".to_owned(),
            "me@build1".to_owned(),
        )]));
    }

    #[test]
    fn choosing_an_unknown_host_changes_nothing_and_names_the_known_ones() {
        hosts();
        let slot = Mutex::new(None);
        let why = choose_in(&slot, "nowhere").err().unwrap_or_default();
        assert!(
            why.contains("no host named \"nowhere\"") && why.contains("build1"),
            "{why}"
        );
        assert_eq!(
            slot.lock().map(|chosen| chosen.clone()).unwrap_or_default(),
            None
        );
    }

    #[test]
    fn choosing_a_configured_host_sets_it_and_local_clears_it() -> Result<(), String> {
        hosts();
        let slot = Mutex::new(None);
        choose_in(&slot, "build1")?;
        assert_eq!(
            slot.lock().map_err(|_| "poisoned")?.as_deref(),
            Some("build1")
        );
        choose_in(&slot, LOCAL_HOST)?;
        assert_eq!(*slot.lock().map_err(|_| "poisoned")?, None);
        Ok(())
    }

    #[test]
    fn the_listing_names_local_and_each_host_with_its_destination() {
        hosts();
        let listed = verb("");
        assert!(listed.starts_with("/host\n  local"), "{listed}");
        assert!(
            listed.contains("build1") && listed.contains("over ssh: me@build1"),
            "{listed}"
        );
        assert!(listed.contains("<- new boxes start here"), "{listed}");
    }
}
