//! Settings Providers rows list login status and never the key; paste writes the login store.

use std::error::Error;
use std::sync::Arc;

use yi_loop::ExecutionMode;
use yi_runtime::{AgentSession, ProviderStream, SessionConfig};
use yi_types::manage::{ManageAction, ManageKind};

type TestResult = Result<(), Box<dyn Error>>;

fn home() -> Result<crate::scratch::Scratch, Box<dyn Error>> {
    let home = crate::scratch::Scratch::new("providers-tab")?;
    unsafe { std::env::set_var("HOME", &*home) };
    unsafe { std::env::remove_var("EXA_API_KEY") };
    Ok(home)
}

#[test]
fn a_provider_row_names_status_and_never_the_key() -> TestResult {
    let home = home()?;
    yi_runtime::manage::paste(&home, "exa", "exa-sekrit-key")?;
    let rows = yi_runtime::manage::list(&home)?;
    let row = rows
        .iter()
        .find(|row| row.kind == ManageKind::Provider && row.id == "exa")
        .ok_or("exa row")?;
    let encoded = serde_json::to_string(row)?;
    assert!(
        !encoded.contains("exa-sekrit-key"),
        "a provider row leaked the key: {encoded}"
    );
    assert_eq!(row.summary, "already set");
    assert_eq!(row.source, "login store");
    Ok(())
}

#[test]
fn paste_writes_the_login_store_and_logout_removes_it() -> TestResult {
    let home = home()?;
    yi_runtime::manage::paste(&home, "exa", "exa-paste-key")?;
    let path = home.join(".yi/providers/tokens/exa.json");
    let written = std::fs::read_to_string(&path)?;
    assert!(written.contains("exa-paste-key"), "{written}");
    yi_runtime::manage::act(
        &home,
        &ManageKind::Provider,
        "exa",
        &ManageAction::Logout,
        None,
    )?;
    assert!(!path.exists(), "logout left {}", path.display());
    Ok(())
}

#[test]
fn paste_is_refused_while_the_env_key_is_in_force() -> TestResult {
    let home = home()?;
    unsafe { std::env::set_var("EXA_API_KEY", "from-env") };
    let refused = yi_runtime::manage::paste(&home, "exa", "pasted");
    let rows = yi_runtime::manage::list(&home)?;
    unsafe { std::env::remove_var("EXA_API_KEY") };
    let why = refused.expect_err("paste must refuse an env key");
    assert!(why.contains("EXA_API_KEY"), "{why}");
    assert!(
        !home.join(".yi/providers/tokens/exa.json").exists(),
        "paste wrote a store file while the env key was in force"
    );
    let row = rows
        .iter()
        .find(|row| row.kind == ManageKind::Provider && row.id == "exa")
        .ok_or("exa row")?;
    assert!(row.actions.is_empty(), "{:?}", row.actions);
    assert_eq!(row.source, "EXA_API_KEY");
    Ok(())
}

#[test]
fn faux_with_no_key_has_no_search_until_a_store_write() -> TestResult {
    let home = home()?;
    std::fs::create_dir_all(home.join(".yi"))?;
    std::fs::write(
        home.join(".yi/config.json"),
        r#"{"model":"faux/faux-1","models":{"primary":"faux/faux-1"}}"#,
    )?;
    assert!(
        yi_runtime::web_search::pick(&home, None)?.is_none(),
        "faux with no key registered search"
    );
    let session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: yi_ai::faux::faux_model(),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        Arc::new(ProviderStream::new(None)),
    );
    yi_runtime::web_search::rebind(&session);
    assert!(
        !session
            .tools()
            .iter()
            .any(|tool| tool.name() == "web_search"),
        "faux with no key gained web_search"
    );
    yi_runtime::manage::paste(&home, "exa", "exa-after-start")?;
    assert!(
        yi_runtime::web_search::pick(&home, None)?.is_some(),
        "a store write left faux without search"
    );
    yi_runtime::web_search::rebind(&session);
    assert!(
        session
            .tools()
            .iter()
            .any(|tool| tool.name() == "web_search"),
        "a store write left the open session without web_search"
    );
    Ok(())
}
