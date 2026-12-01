use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use yi_types::mcp::{config_entry, valid_name};

use crate::config::{config_sources, entries_key, entries_of, load_config};

pub fn scope_path(project: bool, home: &Path) -> PathBuf {
    if project {
        PathBuf::from(".mcp.json")
    } else {
        home.join(".yi/mcp.json")
    }
}

/// One argument is read by [`yi_types::mcp::config_entry`] (`-` reads it from stdin, which keeps
/// a token off the process list); several are a command and its arguments, as the shell split them.
pub fn entry_from(target: &[String]) -> Result<Value, String> {
    match target {
        [one] if one == "-" => {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
                .map_err(|error| format!("cannot read the entry from stdin: {error}"))?;
            config_entry(&text).map(|(_, entry)| entry)
        }
        [one] => config_entry(one).map(|(_, entry)| entry),
        [] => Err("add requires a URL, a command, or a JSON entry".to_owned()),
        [command, args @ ..] => Ok(json!({"command": command, "args": args})),
    }
}

fn write_atomic(path: &Path, text: &str, before: Option<&str>) -> Result<(), String> {
    let now = std::fs::read_to_string(path).ok();
    if now.as_deref() != before {
        return Err(format!(
            "{} changed while it was being edited; nothing was written, run it again",
            path.display()
        ));
    }
    if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let temp = path.with_extension(format!("json.tmp{}", std::process::id()));
    let written = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .and_then(|()| std::fs::rename(&temp, path));
    written.map_err(|error| {
        let _ = std::fs::remove_file(&temp);
        format!("cannot write {}: {error}", path.display())
    })
}

fn mutate(
    path: &Path,
    create: bool,
    change: impl FnOnce(&mut Map<String, Value>) -> Result<(), String>,
) -> Result<(), String> {
    let before = match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(error) if create && error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let mut config: Value = match &before {
        Some(text) => serde_json::from_str(text)
            .map_err(|error| format!("bad JSON in {}: {error}", path.display()))?,
        None => json!({}),
    };
    let key = entries_key(&config);
    let root = config
        .as_object_mut()
        .ok_or_else(|| format!("{}: not a JSON object", path.display()))?;
    let entries = root
        .entry(key)
        .or_insert_with(|| Value::Object(Map::new()))
        .as_object_mut()
        .ok_or_else(|| format!("{}: \"{key}\" is not an object", path.display()))?;
    change(entries)?;
    let mut text = serde_json::to_string_pretty(&config).map_err(|error| error.to_string())?;
    text.push('\n');
    write_atomic(path, &text, before.as_deref())
}

pub fn add(path: &Path, name: &str, entry: Value) -> Result<(), String> {
    if !valid_name(name) {
        return Err(format!(
            "{name:?} is not a server name: use letters, digits, - _ and ., not leading with . or -"
        ));
    }
    mutate(path, true, |entries| {
        if entries.contains_key(name) {
            return Err(format!(
                "{} already has an entry {name}; remove it first",
                path.display()
            ));
        }
        entries.insert(name.to_owned(), entry);
        Ok(())
    })
}

/// The file `yi mcp` may write for `name`: only `~/.yi/mcp.json` and `./.mcp.json`; an entry
/// found only in an editor's file is named, never touched.
pub fn owner(name: &str, home: &Path) -> Result<PathBuf, String> {
    let mut foreign = None;
    for (index, (source, path)) in config_sources(home).enumerate() {
        let Ok(config) = load_config(&path) else {
            continue;
        };
        if !entries_of(&config).is_some_and(|entries| entries.contains_key(name)) {
            continue;
        }
        if index < 2 {
            return Ok(path);
        }
        foreign.get_or_insert(source);
    }
    Err(match foreign {
        Some(source) => {
            format!("{name} comes from {source}, which yi does not edit; change it there")
        }
        None => format!("no server named {name} in ~/.yi/mcp.json or .mcp.json"),
    })
}

pub fn remove(path: &Path, name: &str) -> Result<(), String> {
    mutate(path, false, |entries| {
        entries
            .shift_remove(name)
            .map(|_| ())
            .ok_or_else(|| format!("no entry {name} in {}", path.display()))
    })
}

pub fn set_disabled(path: &Path, name: &str, disabled: bool) -> Result<(), String> {
    mutate(path, false, |entries| {
        let entry = entries
            .get_mut(name)
            .and_then(Value::as_object_mut)
            .ok_or_else(|| format!("no entry {name} in {}", path.display()))?;
        if disabled {
            entry.insert("disabled".to_owned(), Value::Bool(true));
        } else {
            entry.shift_remove("disabled");
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn scratch(tag: &str) -> Result<PathBuf, std::io::Error> {
        let dir = std::env::temp_dir().join(format!("yi-mcp-edit-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    #[test]
    fn an_edit_keeps_the_other_entries_their_keys_and_their_order() -> TestResult {
        let dir = scratch("order")?;
        let path = dir.join("mcp.json");
        std::fs::write(
            &path,
            r#"{"mcpServers":{"zeta":{"url":"https://z/mcp","extra":1},"alpha":{"command":"a"}},"other":true}"#,
        )?;
        add(&path, "mid", json!({"command": "m"}))?;
        set_disabled(&path, "alpha", true)?;
        remove(&path, "mid")?;
        let after: Value = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
        let names: Vec<&String> = after["mcpServers"]
            .as_object()
            .ok_or("no map")?
            .keys()
            .collect();
        assert_eq!(names, ["zeta", "alpha"]);
        assert_eq!(after["mcpServers"]["zeta"]["extra"], 1);
        assert_eq!(after["mcpServers"]["alpha"]["disabled"], true);
        assert_eq!(after["other"], true);
        set_disabled(&path, "alpha", false)?;
        let again: Value = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
        assert!(again["mcpServers"]["alpha"].get("disabled").is_none());
        Ok(())
    }

    #[test]
    fn a_write_is_refused_when_the_file_changed_under_it() -> TestResult {
        let dir = scratch("stale")?;
        let path = dir.join("mcp.json");
        std::fs::write(&path, r#"{"mcpServers":{}}"#)?;
        let stale = Some(r#"{"mcpServers":{"old":{}}}"#);
        let refused = write_atomic(&path, "{}", stale);
        assert!(refused.is_err_and(|why| why.contains("changed while")));
        assert_eq!(std::fs::read_to_string(&path)?, r#"{"mcpServers":{}}"#);
        Ok(())
    }

    #[test]
    fn add_refuses_a_name_already_taken_and_creates_a_missing_file() -> TestResult {
        let dir = scratch("dup")?;
        let path = dir.join("sub/mcp.json");
        add(&path, "one", json!({"url": "https://x/mcp"}))?;
        let again = add(&path, "one", json!({"url": "https://y/mcp"}));
        assert!(again.is_err_and(|why| why.contains("already has")));
        Ok(())
    }

    #[test]
    fn entries_parse_from_a_url_a_command_line_and_a_json_snippet() -> TestResult {
        let words = |text: &str| vec![text.to_owned()];
        assert_eq!(
            entry_from(&words("https://h/mcp"))?,
            json!({"url": "https://h/mcp"})
        );
        assert_eq!(
            entry_from(&words("npx -y pkg"))?,
            json!({"command": "npx", "args": ["-y", "pkg"]})
        );
        assert_eq!(
            entry_from(&words(r#"{"command":"c","env":{"K":"v"}}"#))?["env"]["K"],
            "v"
        );
        assert_eq!(
            entry_from(&words(
                r#"{"mcpServers":{"files":{"url":"https://f/mcp"}}}"#
            ))?,
            json!({"url": "https://f/mcp"})
        );
        assert!(entry_from(&words("ftp://h/mcp")).is_err());
        assert!(entry_from(&words("{}")).is_err());
        assert!(entry_from(&[]).is_err());
        assert!(
            add(
                &scratch("name")?.join("m.json"),
                "--json",
                json!({"command": "c"})
            )
            .is_err()
        );
        Ok(())
    }
}
