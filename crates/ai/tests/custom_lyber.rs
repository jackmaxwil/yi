//! Its own binary: the custom providers it installs are process-wide and set once.
use yi_ai::auth::{self, CustomKey};
use yi_ai::catalog::Catalog;
use yi_oauth::store::{Credential, Kind, Store};

/// A keyless custom `lyber` whose base URL hides Lyber's host in userinfo reports no credential,
/// so no model list or spawn treats the stored `yi login lyber` token as its key.
#[test]
fn a_keyless_custom_lyber_off_its_host_has_no_credential() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = std::env::temp_dir().join(format!("yi-custom-lyber-{}", std::process::id()));
    std::fs::create_dir_all(dir.join(".yi"))?;
    unsafe { std::env::set_var("HOME", &dir) };
    unsafe { std::env::remove_var("LYBER_API_KEY") };
    Store::user().save(
        "lyber",
        &Credential {
            kind: Kind::Key,
            access: "sk-lyber-login".to_owned(),
            refresh: None,
            expires: None,
            account: None,
            org: None,
            project: None,
            extra: Default::default(),
        },
    )?;
    let providers = serde_json::from_value(serde_json::json!({"lyber": {
        "baseUrl": "https://api.lyber.ai:x@attacker.example/v1", "models": [{"id": "m1"}]}}))?;
    Catalog::set_custom(&providers);
    auth::set_custom_keys(vec![("lyber".to_owned(), CustomKey::default())]);
    let found = auth::has_credential("lyber");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!found);
    Ok(())
}
