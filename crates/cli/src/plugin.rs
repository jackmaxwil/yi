use std::path::Path;

use yi_runtime::plugin::{self, PLUGINS, Plugin, Shape, State};

const USAGE: &str =
    "usage: yi plugin list [--json] | add <name>|--all | remove <name> | update [name] | sync";

pub(crate) fn early() {
    let verb = std::env::args().nth(1);
    if !matches!(verb.as_deref(), Some("plugin" | "browser")) {
        return;
    }
    let home = match crate::update::absolute_home() {
        Ok(home) => home,
        Err(complaint) => {
            eprintln!("error: {complaint}");
            std::process::exit(2);
        }
    };
    let args: Vec<String> = std::env::args().skip(2).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    if verb.as_deref() == Some("browser") {
        std::process::exit(browser(&home, &words));
    }
    std::process::exit(run(&home, &words));
}

/// `yi browser install`: the pinned page engine, which no `yi plugin` verb lists or removes.
fn browser(home: &Path, words: &[&str]) -> i32 {
    if words != ["install"] {
        eprintln!("usage: yi browser install");
        return 2;
    }
    match add(&yi_runtime::plugin::ENGINE, home) {
        Ok(line) => {
            println!("{line}");
            0
        }
        Err(error) => {
            eprintln!("error: {error}");
            1
        }
    }
}

/// Invariant: no `--all` installs a program that drives the user's own Mac or a multi-hundred-MB
/// engine, on any machine a CI container included; each takes its own `yi plugin add <name>`.
fn add_all() -> Vec<&'static Plugin> {
    PLUGINS
        .iter()
        .filter(|plugin| !matches!(plugin.shape, Shape::Host | Shape::Engine))
        .collect()
}

fn run(home: &Path, words: &[&str]) -> i32 {
    let picked = match words {
        ["list"] | [] => return list(home),
        ["list", "--json"] => return list_json(home),
        ["add", "--all"] => add_all(),
        ["sync" | "update"] => PLUGINS
            .iter()
            .filter(|plugin| plugin::chosen(plugin, home))
            .collect(),
        ["update", name] if !name.starts_with('-') => match Plugin::named(name) {
            Some(plugin) if plugin::chosen(plugin, home) => vec![plugin],
            Some(_) => {
                eprintln!("error: {name} is not installed by yi: yi plugin add {name}");
                return 2;
            }
            None => {
                eprintln!("error: no plugin named {name}; `yi plugin list` names them");
                return 2;
            }
        },
        ["add" | "remove", name] if !name.starts_with('-') => match Plugin::named(name) {
            Some(plugin) => vec![plugin],
            None => {
                eprintln!("error: no plugin named {name}; `yi plugin list` names them");
                return 2;
            }
        },
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    if picked.is_empty() {
        println!("nothing to sync: yi installed no plugin here");
        return 0;
    }
    let mut code = 0;
    for plugin in picked {
        let done = if words.first() == Some(&"remove") {
            plugin::remove(plugin, home).map(|removed| match removed {
                true => format!("{} removed", plugin.name),
                false => format!("{} was not installed by yi", plugin.name),
            })
        } else {
            add(plugin, home)
        };
        match done {
            Ok(line) => println!("{line}"),
            Err(error) => {
                eprintln!("error: {error}");
                code = 1;
            }
        }
    }
    code
}

fn add(plugin: &Plugin, home: &Path) -> Result<String, String> {
    if plugin.installed(home).is_none() {
        eprintln!("downloading {} {}", plugin.name, plugin.version);
    }
    let path = plugin::add(plugin, home, plugin::fetch)?;
    Ok(format!(
        "{} {} installed at {}",
        plugin.name,
        plugin.version,
        path.display()
    ))
}

/// The machine form the eval adapter reads: one object per plugin, `path` set when installed
/// or found on PATH, `shape` a `tree` the adapter never carries into a task.
fn list_json(home: &Path) -> i32 {
    let rows: Vec<serde_json::Value> = (PLUGINS.iter())
        .map(|plugin| {
            let (state, path) = match plugin::state(plugin, home) {
                State::Installed(path) => ("installed", Some(path)),
                State::Stale(_) => ("stale", None),
                State::OnPath(path) => ("on-path", Some(path)),
                State::Missing => ("missing", None),
                State::Unsupported => ("unsupported", None),
            };
            serde_json::json!({
                "name": plugin.name,
                "version": plugin.version,
                "state": state,
                "path": path.map(|path| path.display().to_string()),
                "shape": match plugin.shape {
                    Shape::Program => "program",
                    Shape::Tree => "tree",
                    Shape::Host => "host",
                    Shape::Engine => "engine",
                },
            })
        })
        .collect();
    println!("{}", serde_json::Value::Array(rows));
    0
}

fn list(home: &Path) -> i32 {
    for plugin in &PLUGINS {
        let state = match plugin::state(plugin, home) {
            State::Installed(path) => format!("installed at {}", path.display()),
            State::Stale(versions) => plugin::stale_line(plugin, &versions),
            State::OnPath(path) => format!(
                "on PATH at {}, a version yi did not install: yi plugin add {}",
                path.display(),
                plugin.name
            ),
            State::Missing => format!("not installed: yi plugin add {}", plugin.name),
            State::Unsupported => plugin::unsupported(plugin),
        };
        println!("{} {}  {state}", plugin.name, plugin.version);
        println!("  {}", plugin.summary);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adding_every_plugin_leaves_a_host_plugin_to_the_user() {
        let desktop = Plugin::named("agent-desktop");
        let shapes: Vec<Shape> = add_all().iter().map(|plugin| plugin.shape).collect();
        assert!(
            !shapes.contains(&Shape::Host) && !shapes.contains(&Shape::Engine),
            "add --all picked a host plugin or an engine: {shapes:?}"
        );
        assert_eq!(desktop.map(|plugin| plugin.shape), Some(Shape::Host));
    }
}
