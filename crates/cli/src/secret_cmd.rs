use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;

pub(crate) fn run(_args: &crate::Args) -> i32 {
    let words: Vec<String> = std::env::args().skip(2).collect();
    match words.first().map(String::as_str) {
        Some("add") => add(words.get(1).map(String::as_str)),
        Some("list") | None => list(),
        Some("rm") | Some("remove") => remove(words.get(1).map(String::as_str)),
        Some(other) => fail(&format!("unknown secret verb {other}: add, list, rm")),
    }
}

fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_owned())
}

fn add(name: Option<&str>) -> i32 {
    let Some(name) = name else {
        return fail("usage: yi secret add <name>, for example github.token");
    };
    let name = match yi_types::secret::SecretName::parse(name) {
        Ok(name) => name,
        Err(reason) => return fail(&reason),
    };
    let name = name.as_str();
    let value = match read_value() {
        Ok(value) if !value.trim().is_empty() => value.trim().to_owned(),
        Ok(_) => return fail("the value is empty"),
        Err(err) => return fail(&err),
    };
    let Ok(home) = home() else {
        return fail("HOME is not set");
    };
    if let Err(err) = yi_runtime::secret::keychain_keep(name, &value) {
        return fail(&err.to_string());
    }
    let (host, header) = yi_runtime::secret::host_header(name);
    if let Err(err) = yi_runtime::secret::remember(&home, name, host.clone(), header) {
        return fail(&format!(
            "the keychain holds it, the registry does not: {err}"
        ));
    }
    println!(
        "saved {name} ({} chars) · {} · keychain",
        value.chars().count(),
        match host {
            Some(host) => format!("wire to {host}"),
            None => "box custody".to_owned(),
        }
    );
    0
}

fn list() -> i32 {
    let Ok(home) = home() else {
        return fail("HOME is not set");
    };
    match yi_runtime::secret::remembered(&home) {
        Ok(entries) if entries.is_empty() => {
            println!("no secrets: add one with yi secret add <name>, or /secret in yi tui");
            0
        }
        Ok(entries) => {
            for (name, custody, host) in entries {
                let face = match host {
                    Some(host) => format!("wire · {host}"),
                    None => format!("{custody:?}"),
                };
                println!("{name}  {face}");
            }
            0
        }
        Err(err) => fail(&err.to_string()),
    }
}

fn remove(name: Option<&str>) -> i32 {
    let Some(name) = name else {
        return fail("usage: yi secret rm <name>");
    };
    let name = match yi_types::secret::SecretName::parse(name) {
        Ok(name) => name,
        Err(reason) => return fail(&reason),
    };
    let name = name.as_str();
    let Ok(home) = home() else {
        return fail("HOME is not set");
    };
    let removed = match yi_runtime::secret::keychain_forget(name) {
        Ok(removed) => removed,
        Err(err) => return fail(&err.to_string()),
    };
    match yi_runtime::secret::forget(&home, name) {
        Ok(dropped) if dropped || removed => {
            println!("removed {name}");
            0
        }
        Ok(_) => fail(&format!("no secret named {name}")),
        Err(err) => fail(&err.to_string()),
    }
}

fn read_value() -> Result<String, String> {
    let stdin = std::io::stdin();
    let mut lock = stdin.lock();
    let mut out = std::io::stderr();
    if lock.is_terminal() {
        let _ = out.write_all(b"value for this secret (hidden): ");
        let _ = out.flush();
        let value = crate::setup::hidden_line(&mut lock, &mut out)?;
        let _ = out.write_all(b"\n");
        return Ok(value);
    }
    let mut text = String::new();
    lock.read_to_string(&mut text)
        .map_err(|err| format!("could not read the value: {err}"))?;
    Ok(text.trim_end_matches('\n').to_owned())
}

fn fail(said: &str) -> i32 {
    eprintln!("secret: {said}");
    2
}
