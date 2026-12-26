//! What the terminal did and the phone did not, each done against a real server.

use super::*;

/// Dies with a list on the phone a person can only read, with a change that never reaches the
/// host's settings file, or with the row still showing the entry just taken away.
#[test]
#[ignore = "needs a built yi: run by just phone-journey"]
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
