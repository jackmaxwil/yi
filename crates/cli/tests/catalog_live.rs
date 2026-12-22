//! Incident: a model the catalog refresh wrote while a session was open answered `unknown model`.

use std::error::Error;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::acp_protocol::{AcpClient, new_faux_session};
use crate::scratch::Scratch;
use crate::yi_bin::yi_command;

type TestResult = Result<(), Box<dyn Error>>;

const ROUTE: &str = "openrouter/deepseek/deepseek-v4.1-flash-1214";

fn ask(client: &mut AcpClient, session: &str, route: &str) -> Result<Value, Box<dyn Error>> {
    let frames = client.request(
        "set",
        "session/set_config_option",
        json!({"sessionId": session, "configId": "model", "type": "id", "value": route}),
    )?;
    frames
        .into_iter()
        .last()
        .ok_or_else(|| "no answer to set_config_option".into())
}

#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn a_model_refreshed_while_the_session_ran_resolves() -> TestResult {
    let dir = Scratch::new_at(Path::new(env!("CARGO_TARGET_TMPDIR")), "catalog-live")?;
    let home = dir.home()?;
    std::fs::write(
        home.join(".yi/config.json"),
        json!({"kernel": {"prewarm": false}, "catalog": {"enabled": false}}).to_string(),
    )?;
    crate::catalog_cache::write(
        &home.join(".yi/catalog"),
        "openrouter",
        &["vendor/known"],
        3,
    )?;
    std::fs::write(dir.join(".gitignore"), "home/\nsessions/\n")?;
    crate::repo::init_repo(&dir)?;
    let mut client = AcpClient::spawn_in(yi_command(&home), &dir, &["--model", "faux/faux-1"])?;
    let session = new_faux_session(&mut client, &dir)?;

    let before = ask(&mut client, &session, ROUTE)?;
    let refused = before["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .to_owned();

    crate::catalog_cache::write(
        &home.join(".yi/catalog"),
        "openrouter",
        &["vendor/known", "deepseek/deepseek-v4.1-flash-1214"],
        3,
    )?;

    let started = Instant::now();
    let deadline = started + Duration::from_secs(6);
    let mut settled = ask(&mut client, &session, ROUTE)?;
    while settled.get("error").is_some() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        settled = ask(&mut client, &session, ROUTE)?;
    }
    let waited = started.elapsed();
    let again = ask(&mut client, &session, ROUTE)?;
    let options = settled["result"]["configOptions"]
        .as_array()
        .and_then(|listed| listed.iter().find(|option| option["configId"] == "model"))
        .and_then(|option| option["currentValue"].as_str().map(str::to_owned))
        .unwrap_or_default();
    println!("refused before the rewrite: {refused}");
    println!("resolved {waited:?} after the rewrite: {options}");

    assert_eq!(
        refused,
        format!("unknown model {ROUTE} (use provider/id)"),
        "the baseline did not reproduce the refusal"
    );
    assert!(
        settled.get("error").is_none(),
        "the refreshed model was still refused: {settled}"
    );
    assert!(
        options == ROUTE,
        "the session did not take the refreshed model: {options}"
    );
    assert!(
        again.get("error").is_none(),
        "a second set of the same model failed: {again}"
    );
    assert!(
        waited <= Duration::from_secs(4),
        "the reload took {waited:?}, past a recheck window and slack"
    );
    Ok(())
}
