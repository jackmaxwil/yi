//! Plugins Yi built on the host for this phone: Yi writes them under `panes/` in the session's
//! folder, and each is copied into the phone's own plugin folder, where the phone runs it.

use std::path::Path;

use serde_json::json;
use yd_core::wire::request::READ;

use super::walk::listing;
use super::{Host, address, whole};

/// Where a phone asks Yi to write a plugin it builds, as Yi on the host reads the words.
pub const WRITES_TO: &str = "panes/ in this session's working folder";
/// The files a plugin is: the app loads it once both are saved.
const FILES: [&str; 2] = ["plugin.json", "pane.js"];
/// The file beside them that names the host a copied plugin came from.
const FROM: &str = "host";
/// The most bytes one plugin file may take; a larger one is left on the host.
const MAX_FILE: usize = 256 * 1024;

/// Copies each plugin under the session's `panes/` that is new or named in `fresh` into `into`;
/// the names it copied. One with a file missing is still being written and waits.
pub fn copy(host: &Host, into: &Path, fresh: &[String], from: Option<&str>) -> Vec<String> {
    let Some(session) = host.session() else {
        return Vec::new();
    };
    let asked = json!({"address": address("panes", true)});
    let Ok(answer) = host.call(&session, READ, asked) else {
        return Vec::new();
    };
    let folders = listing(&answer)
        .0
        .into_iter()
        .filter_map(|name| name.strip_suffix('/'));
    let mut copied = Vec::new();
    for name in folders {
        // Invariant: a folder name from the host is one path part inside the library, or it is
        // skipped: the name is joined under `into` and must not leave it.
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
            continue;
        }
        let at = into.join(name);
        let kept = FILES.iter().all(|file| at.join(file).is_file());
        if kept && !fresh.iter().any(|folder| folder == name) {
            continue;
        }
        let read = |file: &str| {
            whole(
                host,
                &session,
                &address(&format!("panes/{name}/{file}"), false),
                MAX_FILE,
            )
        };
        let Ok(texts) = FILES.map(read).into_iter().collect::<Result<Vec<_>, _>>() else {
            continue;
        };
        let same = FILES.iter().zip(&texts).all(|(file, text)| {
            std::fs::read_to_string(at.join(file)).is_ok_and(|kept| &kept == text)
        });
        let wrote = !same
            && std::fs::create_dir_all(&at).is_ok()
            && FILES
                .iter()
                .zip(&texts)
                .all(|(file, text)| std::fs::write(at.join(file), text).is_ok());
        if wrote {
            if let Some(from) = from {
                std::fs::write(at.join(FROM), from).ok();
            }
            copied.push(name.to_owned());
        }
    }
    copied
}

/// Deletes the plugins in `dir` copied from the host of this key: it is forgotten.
pub fn forget(dir: &Path, from: &str) {
    let folders = std::fs::read_dir(dir).into_iter().flatten().flatten();
    for folder in folders.map(|entry| entry.path()) {
        if std::fs::read_to_string(folder.join(FROM)).is_ok_and(|host| host == from) {
            std::fs::remove_dir_all(folder).ok();
        }
    }
}

/// The plugin folders the transcript's writing calls since `after` name: the part of a written
/// path after `panes/`, up to the next separator.
pub fn written(transcript: &yd_core::reduce::turns::Transcript, after: u64) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for call in transcript.tools.values() {
        if call.order <= after || !yi_types::event::writes(&call.name, &call.details) {
            continue;
        }
        let Ok(text) = serde_json::to_string(&call.args) else {
            continue;
        };
        let mut rest = text.as_str();
        while let Some((_, after)) = rest.split_once("panes/") {
            let name = after.split(['/', '"', '\\']).next().unwrap_or_default();
            if !name.is_empty() && !names.iter().any(|seen| seen == name) {
                names.push(name.to_owned());
            }
            rest = after;
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use yd_core::ids::ThreadId;

    use super::super::page::tests::peer;
    use super::*;

    /// Dies with a plugin Yi built on the host never reaching the phone, one copied before its
    /// script is saved (a phone would run half a plugin), or one copied again though unchanged.
    #[test]
    fn a_plugin_yi_built_on_the_host_is_copied_whole_into_the_phones_folder()
    -> Result<(), Box<dyn std::error::Error>> {
        let (host, _said, _client) = peer()?;
        host.aim(Some(ThreadId::new("s1")));
        let into = std::env::temp_dir().join(format!("yi-phone-plugins-{}", std::process::id()));
        let _fresh = std::fs::remove_dir_all(&into);
        assert_eq!(copy(&host, &into, &[], Some("ab")), ["queue-depth"]);
        let script = std::fs::read_to_string(into.join("queue-depth/pane.js"))?;
        assert_eq!(script, "module.exports = {};");
        assert!(!into.join("half").exists(), "half a plugin was copied");
        assert!(
            copy(&host, &into, &[], Some("ab")).is_empty(),
            "an unchanged plugin was copied again"
        );
        std::fs::create_dir_all(into.join("own"))?;
        forget(&into, "cd");
        assert!(into.join("queue-depth").exists(), "another host's went");
        forget(&into, "ab");
        assert!(!into.join("queue-depth").exists(), "its host is forgotten");
        assert!(into.join("own").exists(), "the phone's own plugin went");
        std::fs::remove_dir_all(&into)?;
        Ok(())
    }
}
