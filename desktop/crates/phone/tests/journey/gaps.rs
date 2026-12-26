//! What the terminal did and the phone did not, each done against a real server.

use super::*;

/// Dies with a list on the phone a person can only read, with a change that never reaches the
/// host's settings file, or with the row still showing the entry just taken away.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn a_list_setting_changed_on_the_phone_is_in_the_hosts_file() -> Check {
    let host = Host::start()?;
    let mut phone = Phone::first_run(&host.home);
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.press("phone.back")?;
    phone.press("narrow.bar.all")?;
    phone.press("narrow.all.settings")?;
    phone.until("the settings are read", |_, model| {
        !model.wire.settings.is_empty()
    })?;
    phone.press(".group.Permissions")?;
    let row = ".control.permissions.allowWrite";
    phone.press(row)?;
    for folder in ["~/Größe", "~/notes"] {
        phone.typed(&format!("{row}.add"), folder)?;
        phone.press(&format!("{row}.go"))?;
    }
    let held = || -> Result<serde_json::Value, Box<dyn Error>> {
        let file = std::fs::read_to_string(host.home.join(".yi/config.json"))?;
        let file: serde_json::Value = serde_json::from_str(&file)?;
        Ok(file["permissions"]["allowWrite"].clone())
    };
    phone.until("the host answers", |_, model| !model.wire.setting())?;
    assert_eq!(held()?, serde_json::json!(["~/Größe", "~/notes"]));
    phone.press(&format!("{row}.remove.0"))?;
    phone.until("the host answers", |_, model| !model.wire.setting())?;
    assert_eq!(held()?, serde_json::json!(["~/notes"]));
    phone.rect(&format!("{row}.remove.0"))?;
    assert!(phone.rect(&format!("{row}.remove.1")).is_err());
    Ok(())
}

/// Every file under `dir` that holds `bytes`.
fn holding(dir: &Path, bytes: &[u8]) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            found.extend(holding(&path, bytes)?);
        } else if path.is_file() {
            let held = std::fs::read(&path)?;
            if held.windows(bytes.len()).any(|part| part == bytes) {
                found.push(path);
            }
        }
    }
    Ok(found)
}

/// Dies with a secret typed on a phone not reaching the keychain of the machine Yi runs on, or
/// left in any file of either: the phone's draft and cache, the session, the daemon's log.
#[test]
#[ignore = "journey: needs a built yi; run `just phone-journey` in desktop/"]
fn a_secret_typed_on_the_phone_is_in_the_hosts_keychain_alone() -> Check {
    const VALUE: &str = "ghp-größe-0123456789";
    let host = Host::start()?;
    let script = host.home.join("security.sh");
    let body = "#!/bin/sh\n[ \"$1\" = add-generic-password ] && cat > \"$HOME/keychain\"\n";
    std::fs::write(&script, body)?;
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    let folder = host.home.with_file_name("phone");
    let mut phone = Phone::first_run(&folder);
    phone.pair(&host.relay, &host.code()?)?;
    phone.joined()?;
    phone.prompted_once(&host.project())?;
    phone.typed(".composer.input", "/secret github.token")?;
    phone.press(".composer.send")?;
    phone.until("the value is asked for", |_, model| {
        model.wire.secret.is_some()
    })?;
    phone.typed(".composer.secret.input", VALUE)?;
    phone.press(".composer.secret.keep")?;
    phone.until("the host kept it", |_, model| model.wire.secret.is_none())?;
    let keychain = host.home.join("keychain");
    assert_eq!(std::fs::read_to_string(&keychain)?, VALUE);
    let all = host.home.parent().ok_or("no folder")?;
    assert_eq!(holding(all, VALUE.as_bytes())?, [keychain]);
    Ok(())
}
