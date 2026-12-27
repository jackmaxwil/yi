//! What the terminal does in its own process and an app asks the server for, over `yi serve`.

use std::error::Error;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use serde_json::{Value, json};

use crate::reaped::Reaped;
use crate::scratch::Scratch;
use crate::serve_daemon::{DaemonClient, new_session};
use crate::serve_signals::alive;

type TestResult = Result<(), Box<dyn Error>>;

/// A server set by `config` whose home holds `files`, a client of it, and a session in its `repo`.
fn served(
    mut config: Value,
    files: &[(&str, &str)],
) -> Result<(Scratch, Reaped, DaemonClient, String), Box<dyn Error>> {
    let dir = Scratch::new("yi-gaps")?;
    let (home, repo) = (dir.join("home"), dir.join("repo"));
    std::fs::create_dir_all(&repo)?;
    // A new home would build a kernel's whole environment before the first turn.
    config["kernel"] = json!({"prewarm": false});
    let config = config.to_string();
    for (name, holds) in files.iter().chain(&[(".yi/config.json", config.as_str())]) {
        let path = home.join(name);
        std::fs::create_dir_all(path.parent().ok_or("no folder")?)?;
        std::fs::write(path, holds)?;
    }
    // Never the machine's own keychain: what it is given goes to a file, or is refused.
    let fake = dir.join("fake-security");
    let body = "if [ \"$1\" != add-generic-password ]; then exit 1; fi\n\
        if [ -e \"$HOME/locked\" ]; then echo 'the keychain is locked' >&2; exit 1; fi\n\
        if [ -e \"$HOME/asks\" ]; then : > \"$HOME/asked\"; fi\n\
        while [ -e \"$HOME/asks\" ]; do sleep 0.05; done\n\
        cat > \"$HOME/kept\"";
    std::fs::write(&fake, format!("#!/bin/sh\n{body}\n"))?;
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700))?;
    let mut command = crate::yi_bin::yi_command(&home);
    command.env("YI_SECURITY_CLI", &fake);
    let model = ["--model", "faux/faux-1"];
    let (daemon, socket) = crate::daemon::spawn_daemon_from(command, &dir, &home, &model)?;
    let daemon = Reaped(daemon);
    let mut client = DaemonClient::connect(&socket)?;
    client.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let session = new_session(&mut client, "n", &repo)?;
    Ok((dir, daemon, client, session))
}

/// Dies with `/server:prompt` refused as an unknown command outside `yi --solo`.
#[test]
fn an_mcp_servers_prompt_runs_from_any_client() -> TestResult {
    let server = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mcp_fixture_server.py");
    let servers = json!({"mcpServers": {
        "fixture": {"command": "python3", "args": [server.display().to_string()]}
    }});
    let (_dir, _daemon, mut client, session) = served(
        json!({"mcp": {"enabled": true}}),
        &[(".yi/mcp.json", &servers.to_string())],
    )?;
    let line = |text: &str| json!({"sessionId": session, "line": text});
    let slash = "fixture:review src/Maß.rs größer";
    client.send("p", "_yi/slash", line(slash))?;
    // The turn it starts holds the line as the person's own words; the answer names it too.
    client.read_until(|frame| {
        frame["method"] == "session/update" && frame.to_string().contains("src/Maß.rs größer")
    })?;
    let missing = client.request("m", "_yi/slash", line("fixture:nosuch"))?;
    let missing = missing["result"]["text"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(!missing.contains("unknown command"), "{missing}");
    assert!(
        missing.contains("nosuch"),
        "the server's own refusal: {missing}"
    );
    Ok(())
}

fn until<T>(what: &str, ready: impl Fn() -> Option<T>) -> Result<T, Box<dyn Error>> {
    let begun = std::time::Instant::now();
    loop {
        if let Some(found) = ready() {
            return Ok(found);
        }
        if begun.elapsed() > std::time::Duration::from_secs(30) {
            return Err(format!("waited 30 s for {what}").into());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// The process `path` names, once a server wrote it there; `not` is one read before.
fn started(path: &Path, not: &str) -> Result<String, Box<dyn Error>> {
    until("the server to start", || {
        let pid = std::fs::read_to_string(path).unwrap_or_default();
        (!pid.trim().is_empty() && pid != not).then_some(pid)
    })
}

fn gone(pid: &str) -> TestResult {
    until("the server to end", || (!alive(pid.trim())).then_some(()))
}

/// Dies with a prompt's server that never answers holding every other request, or running on
/// after its session was reloaded or its host stopped.
#[test]
fn a_prompts_server_that_never_answers_holds_nothing_and_is_ended() -> TestResult {
    let hang = "echo $$ > \"$HOME/slow\"; exec sleep 600";
    let servers = json!({"mcpServers": {"slow": {"command": "sh", "args": ["-c", hang]}}});
    let (dir, mut daemon, mut client, session) = served(
        json!({"mcp": {"enabled": true}}),
        &[(".yi/mcp.json", &servers.to_string())],
    )?;
    let line = |text: &str| json!({"sessionId": session, "line": text});
    let slow = dir.join("home/slow");
    client.send("p", "_yi/slash", line("slow:hi"))?;
    let first = started(&slow, "")?;
    let meanwhile = client.request("m", "_yi/slash", line("queue"))?;
    assert!(meanwhile["result"]["text"].is_string(), "{meanwhile}");
    let cancel =
        json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": session}});
    client.send_line(&cancel.to_string())?;
    let answered = client.read_until(|frame| frame["id"] == "p")?;
    let answered = answered.last().ok_or("no answer")?;
    let said = answered["result"]["text"].as_str().unwrap_or_default();
    assert!(
        said.starts_with("/slow:hi: ") && said.contains("was stopped"),
        "{said}"
    );
    gone(&first)?;
    client.send("q", "_yi/slash", line("slow:hi"))?;
    let second = started(&slow, &first)?;
    let reload = client.request("r", "_yi/slash", line("reload project"))?;
    let reload = reload["result"]["text"].as_str().unwrap_or_default();
    assert!(!reload.contains("refused"), "{reload}");
    gone(&second)?;
    client.send("l", "_yi/slash", line("slow:hi"))?;
    let third = started(&slow, &second)?;
    client.send("s", "_yi/shutdown", json!({}))?;
    daemon.0.wait()?;
    gone(&third)
}

/// Dies with a line that names a server nobody can reach, or a mistyped one, answered with nothing
/// and sent to the model as the person's words.
#[test]
fn a_prompt_of_a_server_out_of_reach_says_why_and_asks_no_model() -> TestResult {
    let servers = json!({"mcpServers": {"broken": {"command": "false"}}});
    let (_dir, _daemon, mut client, session) = served(
        json!({"mcp": {"enabled": true}}),
        &[(".yi/mcp.json", &servers.to_string())],
    )?;
    for (id, name) in [("b", "broken:hi"), ("t", "brokn:hi")] {
        let line = format!("{name} größer");
        client.send(id, "_yi/slash", json!({"sessionId": session, "line": line}))?;
        let frames = client.read_until(|frame| frame["id"] == id)?;
        let answer = frames.last().ok_or("no answer")?;
        let said = answer["result"]["text"].as_str().unwrap_or_default();
        let why = said.strip_prefix(&format!("/{name}: ")).unwrap_or_default();
        assert!(!why.is_empty(), "{answer}");
        let asked = frames.iter().any(|frame| {
            frame["method"] == "session/update" && frame.to_string().contains("größer")
        });
        assert!(!asked, "the line went to the model: {frames:?}");
    }
    Ok(())
}

/// Dies with a list one client changed written over by another from its older copy: a rule taken
/// out of `permissions.allow` came back.
#[test]
fn a_list_changed_by_one_client_is_not_put_back_by_another() -> TestResult {
    let id = "permissions.allow";
    let allow = json!({"permissions": {"allow": ["bash rm *", "bash größer*"]}});
    let (dir, _daemon, mut phone, _session) = served(allow, &[])?;
    let mut mac = DaemonClient::connect(&dir.join("yi.sock"))?;
    mac.request("i", "initialize", json!({"protocolVersion": 2}))?;
    let held = |answer: &Value| {
        let mut rows = answer["result"]["rows"].as_array().into_iter().flatten();
        let row = rows.find(|row| row["id"] == id);
        row.map(|row| row["value"].clone()).unwrap_or_default()
    };
    let read = held(&phone.request("a", "_yi/settings", json!({}))?);
    assert_eq!(read, json!(["bash rm *", "bash größer*"]));
    let over = |value: Value, was: &Value| json!({"id": id, "value": value, "was": was});
    let taken = json!(["bash größer*"]);
    let said = mac.request("b", "_yi/set_default", over(taken.clone(), &read))?;
    assert_eq!(held(&said), taken, "{said}");
    let grown = json!(["bash rm *", "bash größer*", "bash just *"]);
    let said = phone.request("c", "_yi/set_default", over(grown, &read))?;
    let why = "permissions.allow was changed elsewhere, so this change was not saved";
    assert_eq!(said["error"]["message"], why, "{said}");
    assert_eq!(held(&phone.request("d", "_yi/settings", json!({}))?), taken);
    // Two changes sent before either answer each name the value the one before leaves.
    let (first, second) = (json!(["bash a"]), json!(["bash a", "bash b"]));
    phone.send("e", "_yi/set_default", over(first.clone(), &taken))?;
    let said = phone.request("f", "_yi/set_default", over(second.clone(), &first))?;
    assert_eq!(held(&said), second, "{said}");
    Ok(())
}

/// Every file under `dir` that holds `bytes`.
fn holding(dir: &Path, bytes: &[u8]) -> Result<Vec<std::path::PathBuf>, Box<dyn Error>> {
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

/// Dies with a secret given at an app kept anywhere but the keychain, said back, or lost with no
/// reason given when the keychain refuses it; or with the server held while the keychain asks.
#[test]
fn a_secret_given_at_an_app_goes_to_the_keychain_alone() -> TestResult {
    const VALUE: &str = "ghp-größe-0123456789";
    let (dir, _daemon, mut client, session) = served(json!({}), &[])?;
    let give = |name: &str| json!({"sessionId": session, "name": name, "value": VALUE});
    let kept = client.request("s", "_yi/secret", give("github.token"))?;
    let said = kept["result"]["text"].as_str().unwrap_or_default();
    assert_eq!(kept["result"]["ok"], true, "{kept}");
    assert!(
        said.contains("github.token") && said.contains("api.github.com"),
        "{said}"
    );
    let home = dir.join("home");
    assert_eq!(std::fs::read_to_string(home.join("kept"))?, VALUE);
    std::fs::write(home.join("asks"), "")?;
    client.send("w", "_yi/secret", give("github.token"))?;
    let other = json!({"sessionId": session, "line": "queue"});
    let meanwhile = client.request("o", "_yi/slash", other)?;
    assert!(meanwhile["result"]["text"].is_string(), "{meanwhile}");
    std::fs::remove_file(home.join("asks"))?;
    let waited = client.read_until(|frame| frame["id"] == "w")?;
    let waited = waited.last().ok_or("no answer")?;
    assert_eq!(waited["result"]["ok"], true, "{waited}");
    let refused = client.request("b", "_yi/secret", give("../oops"))?;
    assert_eq!(refused["result"]["ok"], false, "{refused}");
    std::fs::write(home.join("locked"), "")?;
    let locked = client.request("l", "_yi/secret", give("db.pass"))?;
    assert_eq!(locked["result"]["ok"], false, "{locked}");
    let why = locked["result"]["text"].as_str().unwrap_or_default();
    assert_eq!(why, "secret broker refused: the keychain is locked");
    let answers = format!("{kept}{refused}{locked}");
    assert!(!answers.contains("0123456789"), "{answers}");
    assert_eq!(holding(&dir, VALUE.as_bytes())?, [home.join("kept")]);
    Ok(())
}

/// Dies with a secret given while its project restarts never answered: the app's card waited on.
#[test]
fn a_secret_asked_about_as_its_project_restarts_is_answered() -> TestResult {
    let (dir, _daemon, mut client, session) = served(json!({}), &[])?;
    let home = dir.join("home");
    std::fs::write(home.join("asks"), "")?;
    let give = json!({"sessionId": session, "name": "db.pass", "value": "größe-1"});
    client.send("w", "_yi/secret", give)?;
    until("the keychain to ask", || {
        home.join("asked").exists().then_some(())
    })?;
    let line = json!({"sessionId": session, "line": "reload project"});
    client.send("r", "_yi/slash", line)?;
    let frames = client.read_until(|frame| frame["id"] == "w")?;
    let left = frames.last().ok_or("no answer")?;
    assert_eq!(
        left["error"]["message"],
        yi_types::acp_update::LEFT_OPEN,
        "{left}"
    );
    std::fs::remove_file(home.join("asks"))?;
    Ok(())
}

/// Kimi Code's own reference reply (packages/oauth/test/managed-usage.test.ts:97-103), its reset
/// times a year on, and one limit almost untouched.
const KIMI_USAGES: &str = r#"{"goods_version":2,"usages":{
    "limit_5h":{"used_ratio":0.3,"reset_time":"2099-09-11T18:00:00Z"},
    "limit_7d":{"used_ratio":0.004,"reset_time":"2099-09-17T00:00:00Z"},
    "limit_month_code":{"used_ratio":0.92}}}"#;

/// Dies with a subscription's limits an app can only read as text, with a provider that cannot be
/// read hiding the rest, or with the server held while a provider is slow to answer.
#[test]
fn an_app_reads_what_a_subscription_has_left() -> TestResult {
    let provider = std::net::TcpListener::bind("127.0.0.1:0")?;
    let at = format!("http://{}", provider.local_addr()?);
    let profile = json!({
        "kind": "device-code", "client_id": "x", "device_authorization": at, "token": at,
        "api_base": at,
    });
    let login = json!({"version": 1, "kind": "oauth", "access": "a"}).to_string();
    let (_dir, _daemon, mut client, session) = served(
        json!({}),
        &[
            (".yi/oauth/kimi.json", &profile.to_string()),
            (".yi/providers/tokens/kimi.json", &login),
        ],
    )?;
    let of = |provider: &str| json!({"sessionId": session, "provider": provider});
    let own = client.request("o", "_yi/quota", of(""))?;
    let why = own["error"]["message"].as_str().unwrap_or_default();
    assert!(why.starts_with("faux has no subscription quota"), "{own}");

    client.send("k", "_yi/quota", of("kimi"))?;
    let (mut asks, _) = provider.accept()?;
    let line = json!({"sessionId": session, "line": "queue"});
    let meanwhile = client.request("m", "_yi/slash", line)?;
    assert!(meanwhile["result"]["text"].is_string(), "{meanwhile}");
    let reply = crate::loopback::reply("200 OK", "application/json", KIMI_USAGES);
    std::io::Write::write_all(&mut asks, reply.as_bytes())?;
    let read = client.read_until(|frame| frame["id"] == "k")?;
    let read = read.last().ok_or("no answer")?;
    let kimi = &read["result"]["sections"][0];
    let limits = kimi["groups"][0]["windows"].as_array().ok_or("no limits")?;
    let said: Vec<_> = (limits.iter())
        .map(|limit| (limit["label"].as_str(), limit["percent"].as_str()))
        .collect();
    let want = [("monthly code", "92%"), ("5-hour", "30%"), ("7-day", "<1%")];
    assert_eq!(
        said,
        want.map(|(label, percent)| (Some(label), Some(percent)))
    );
    assert_eq!(limits[1]["used"], 0.3);
    let resets = limits[1]["resets"].as_str().unwrap_or_default();
    assert!(resets.contains("2099-09-11"), "{resets}");
    assert!(limits[0].get("resets").is_none(), "{read}");

    let refused = client.request("a", "_yi/quota", of("anthropic"))?;
    let section = &refused["result"]["sections"][0];
    assert_eq!(section["provider"], "anthropic");
    let why = section["error"].as_str().unwrap_or_default();
    assert!(why.contains("yi login anthropic"), "{refused}");
    Ok(())
}

/// Dies with an app unable to list what `$` may name before a chat exists, with the project's own
/// skill missing or the owner's drawn over it, or with a folder outside the asker's reach guessed.
#[test]
fn an_app_lists_the_skills_a_folder_may_use() -> TestResult {
    let skill = |what: &str| format!("---\nname: réviser\ndescription: {what}\n---\nRead it.\n");
    let (dir, _daemon, mut client, _) = served(
        json!({}),
        &[
            (".yi/skills/réviser/SKILL.md", &skill("the owner's own")),
            (
                "../repo/.yi/skills/réviser/SKILL.md",
                &skill("the project's"),
            ),
        ],
    )?;
    let mut of = |id: &str, cwd: &str| -> Result<Vec<String>, Box<dyn Error>> {
        let listed = client.request(id, "_yi/skills", json!({"cwd": cwd}))?;
        let skills = listed["result"]["skills"].as_array().ok_or("no list")?;
        let mine = skills.iter().filter(|skill| skill["name"] == "réviser");
        Ok(mine.map(|skill| skill["description"].to_string()).collect())
    };
    let (repo, home) = (dir.join("repo"), dir.join("home"));
    let repo = of("r", &repo.display().to_string())?;
    assert_eq!(repo, ["\"the project's\""]);
    assert_eq!(
        of("h", &home.display().to_string())?,
        ["\"the owner's own\""]
    );
    let refused = client.request("x", "_yi/skills", json!({"cwd": "repo"}))?;
    let why = &refused["error"]["message"];
    assert_eq!(*why, "repo: a folder is named by its absolute path");
    Ok(())
}
