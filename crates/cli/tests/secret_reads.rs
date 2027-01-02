//! When a kept value is read back. macOS may put a question on the screen for each read, so every
//! read counts: Yi asked for each secret at each start once, and flooded the person with them.

use std::io::{Read, Write};
use std::path::Path;
use std::thread;

use yi_runtime::secret::{SecretBroker, remember};

use crate::acp_client_tools::{Worker, reply, scratch, session_id, tool_result};
use crate::scratch::Scratch;
use crate::secret_box::{LIMIT, gone, never, pid_in};
use crate::yi_bin::{FAKE_SECURITY, secret_broker_with};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const VALUE: &str = "s3cr3t-value-12345";
const FILL: &str = "printf %s {{secret:db.pass}} | wc -c";

/// A home whose registry names two secrets for commands and one for `host`; the keychain holds one.
fn home(host: &str) -> Result<Scratch, Box<dyn std::error::Error>> {
    let home = Scratch::new("yi-secret-reads")?;
    remember(&home, "db.pass", None, None)?;
    remember(&home, "aws.key", None, None)?;
    let header = Some("Authorization: token {}".to_owned());
    remember(&home, "github.token", Some(host.to_owned()), header)?;
    std::fs::write(home.join("kept"), VALUE)?;
    Ok(home)
}

fn chat(home: &Path) -> Result<SecretBroker, Box<dyn std::error::Error>> {
    secret_broker_with(home, FAKE_SECURITY)
}

/// Each call of the keychain's tool, by its verb.
fn calls(home: &Path) -> Vec<String> {
    let said = std::fs::read_to_string(home.join("security.calls")).unwrap_or_default();
    said.lines().map(str::to_owned).collect()
}

fn refusal(broker: &SecretBroker, home: &Path) -> String {
    match broker.spawn_command(FILL, home, LIMIT, &never()) {
        Ok(ran) => format!("ran: {ran:?}"),
        Err(why) => why.to_string(),
    }
}

/// One request to the broker's own port, as `curl` sends it.
fn get(route: &str) -> Result<String, String> {
    let rest = route.strip_prefix("http://").unwrap_or(route);
    let (at, path) = rest.split_once('/').ok_or("no path")?;
    let mut stream = std::net::TcpStream::connect(at).map_err(|error| error.to_string())?;
    let ask = format!("GET /{path}/user HTTP/1.1\r\nHost: {at}\r\n\r\n");
    let mut said = String::new();
    stream
        .write_all(ask.as_bytes())
        .and_then(|()| stream.read_to_string(&mut said))
        .map_err(|error| error.to_string())?;
    Ok(said)
}

/// Dies with a keychain asked at the start of a chat, for a secret nobody used.
#[test]
fn a_start_with_kept_secrets_asks_the_keychain_nothing() -> TestResult {
    let home = home("api.github.com")?;
    let broker = chat(&home)?;
    let names: Vec<String> = broker.names()?.into_iter().map(|name| name.0).collect();
    assert_eq!(names, ["aws.key", "db.pass", "github.token"]);
    broker.mask("nothing to hide")?;
    broker.rewrite_command("curl https://api.github.com/user")?;
    broker.spawn_command("true", &home, LIMIT, &never())?;
    assert_eq!(calls(&home), Vec::<String>::new());
    Ok(())
}

/// Dies with a value read at each use, or handed out unmasked once it is read.
#[test]
fn the_first_use_reads_a_value_once() -> TestResult {
    let home = home("api.github.com")?;
    let broker = chat(&home)?;
    for _ in 0..2 {
        assert_eq!(
            broker
                .spawn_command(FILL, &home, LIMIT, &never())?
                .stdout
                .trim(),
            "18"
        );
    }
    assert_eq!(broker.mask(VALUE)?, "{{secret:db.pass}}");
    assert_eq!(calls(&home), ["find-generic-password"]);
    Ok(())
}

/// Dies with two questions on the screen for two requests that need one value at the same moment.
#[test]
fn two_needs_at_once_read_once() -> TestResult {
    let upstream = std::net::TcpListener::bind("127.0.0.1:0")?;
    let host = format!("http://{}", upstream.local_addr()?);
    let home = home(&host)?;
    let broker = chat(&home)?;
    let route = broker.route("github.token");
    std::fs::write(home.join("asks"), "")?;
    let asked: Vec<_> = (0..2)
        .map(|_| {
            let route = route.clone();
            crate::threads::spawn(move || get(&route))
        })
        .collect();
    let begun = std::time::Instant::now();
    while !home.join("asked").exists() && begun.elapsed().as_secs() < 20 {
        thread::sleep(std::time::Duration::from_millis(10));
    }
    // While the person is asked, the broker still answers what needs no value.
    assert_eq!(broker.mask("free")?, "free");
    std::fs::remove_file(home.join("asks"))?;
    for _ in 0..2 {
        let (mut stream, _) = upstream.accept()?;
        let mut bytes = [0_u8; 4096];
        let count = stream.read(&mut bytes)?;
        let sent = String::from_utf8_lossy(bytes.get(..count).unwrap_or_default()).into_owned();
        assert!(
            sent.contains(&format!("Authorization: token {VALUE}")),
            "{sent}"
        );
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")?;
    }
    for answer in asked {
        let answer = answer.join().map_err(|_| "a request panicked")??;
        assert!(answer.ends_with("ok"), "{answer}");
    }
    assert_eq!(calls(&home), ["find-generic-password"]);
    Ok(())
}

/// Dies with a refused read asked again by itself, in the same chat or in another one.
#[test]
fn a_refused_read_is_said_in_words_and_not_asked_again() -> TestResult {
    let home = home("api.github.com")?;
    std::fs::write(home.join("denied"), "")?;
    let first = chat(&home)?;
    let why =
        "secret broker refused: the keychain did not give db.pass: User canceled the operation.";
    for broker in [&first, &first, &chat(&home)?] {
        let said = refusal(broker, &home);
        assert!(said.starts_with(why), "{said}");
        let way = "gives /secret db.pass or starts Yi anew; `yi secret rm db.pass` removes it";
        assert!(said.contains(way), "no way out: {said}");
    }
    assert_eq!(calls(&home), ["find-generic-password"]);
    let wire = get(&first.route("github.token"))?;
    assert!(wire.starts_with("HTTP/1.1 403"), "{wire}");
    assert!(wire.contains("did not give github.token"), "{wire}");
    get(&first.route("github.token"))?;
    assert_eq!(calls(&home).len(), 2);

    // The person takes it up by hand, so the next need asks, though the keychain had it already.
    std::fs::remove_file(home.join("denied"))?;
    let kept = crate::secret_verbs::add(&home, "db.pass", VALUE)?;
    let said = String::from_utf8_lossy(&kept.stderr).into_owned();
    let told = "db.pass is kept already, and Yi may ask the keychain for it again now";
    assert!(said.contains(told), "{said}");
    assert!(
        said.contains("`yi secret rm db.pass` removes the"),
        "{said}"
    );
    assert_eq!(
        first
            .spawn_command(FILL, &home, LIMIT, &never())?
            .stdout
            .trim(),
        "18"
    );
    Ok(())
}

/// Dies with each chat that follows a refused one asking again, for as long as the server runs.
#[test]
fn a_refusal_lasts_as_long_as_the_server() -> TestResult {
    let dir = Scratch::new("yi-secret-served")?;
    let home = home("api.github.com")?;
    std::fs::write(home.join("denied"), "")?;
    let command = crate::yi_bin::yi_command(&home);
    let (server, _socket) = crate::daemon::spawn_daemon_from(command, &dir, &home, &[])?;
    let server = crate::reaped::Reaped(server);
    for _ in 0..2 {
        refusal(&chat(&home)?, &home);
    }
    assert_eq!(calls(&home).len(), 1);
    drop(server);
    refusal(&chat(&home)?, &home);
    assert_eq!(calls(&home).len(), 2, "a new start may ask");
    Ok(())
}

/// Dies with a chat that answers nobody while its command waits for the person at the keychain, or
/// with the value it was given put before the model.
#[test]
fn a_chat_answers_while_the_keychain_asks() -> TestResult {
    let dir = scratch("secret-read")?;
    let home = dir.join("home");
    remember(&home, "db.pass", None, None)?;
    std::fs::write(home.join("kept"), VALUE)?;
    std::fs::write(home.join("asks"), "")?;
    let ask = serde_json::json!({"command": "printf %s {{secret:db.pass}}"});
    let faux = Worker::cassette(&dir, &[reply(Some(("bash", ask))), reply(None)])?;
    let mut command = crate::yi_bin::yi_command(&home);
    command.env("YI_SECURITY_CLI", FAKE_SECURITY);
    let model = ["--model", "faux/faux-1", "--faux", &faux, "--yolo"];
    let mut worker = Worker::spawn_from(command, &dir, &model)?;
    let session = session_id(&worker.new_session(&dir, serde_json::json!([]))?)?;
    worker.prompt(&session)?;
    let begun = std::time::Instant::now();
    while !home.join("asked").exists() {
        assert!(begun.elapsed().as_secs() < 20, "the keychain was not asked");
        thread::sleep(std::time::Duration::from_millis(10));
    }
    let line = serde_json::json!({"sessionId": session, "line": "queue"});
    let said = worker.call("_yi/slash", line)?;
    assert!(said["result"]["text"].is_string(), "{said}");
    assert!(
        home.join("asks").exists() && begun.elapsed().as_secs() < 15,
        "it waited"
    );
    std::fs::remove_file(home.join("asks"))?;
    let read = tool_result(&worker.settle()?)?;
    assert_eq!(read, ("{{secret:db.pass}}".to_owned(), false));
    assert_eq!(calls(&home), ["find-generic-password"]);
    Ok(())
}

/// Dies with a command that holds a secret running on past Esc, or past the limit every other
/// command has.
#[test]
fn a_command_with_a_secret_stops_on_esc_and_at_its_limit() -> TestResult {
    let dir = scratch("secret-stop")?;
    let home = dir.join("home");
    remember(&home, "db.pass", None, None)?;
    std::fs::write(home.join("kept"), VALUE)?;
    let long = |file: &str| format!("echo $$ > {file}; exec sleep 300 # {{{{secret:db.pass}}}}");
    let first = serde_json::json!({"command": long("first")});
    let second = serde_json::json!({"command": long("second"), "timeout_secs": 1});
    let turns = [
        reply(Some(("bash", first))),
        reply(Some(("bash", second))),
        reply(None),
    ];
    let faux = Worker::cassette(&dir, &turns)?;
    let mut command = crate::yi_bin::yi_command(&home);
    command.env("YI_SECURITY_CLI", FAKE_SECURITY);
    let model = ["--model", "faux/faux-1", "--faux", &faux, "--yolo"];
    let mut worker = Worker::spawn_from(command, &dir, &model)?;
    let session = session_id(&worker.new_session(&dir, serde_json::json!([]))?)?;
    worker.prompt(&session)?;
    let repo = dir.join("repo");
    let pid = pid_in(&repo.join("first"))?;
    worker.call("session/cancel", serde_json::json!({"sessionId": session}))?;
    gone(&pid)?;
    worker.settle()?;
    worker.prompt(&session)?;
    let pid = pid_in(&repo.join("second"))?;
    gone(&pid)?;
    let (said, failed) = tool_result(&worker.settle()?)?;
    assert!(failed && said.contains("[timed out after 1s"), "{said}");
    Ok(())
}

/// Dies with a locked keychain asked again and again, or told to the model in no words.
#[test]
fn a_locked_keychain_is_asked_once() -> TestResult {
    let home = home("api.github.com")?;
    std::fs::write(home.join("locked"), "")?;
    let broker = chat(&home)?;
    for _ in 0..2 {
        let said = refusal(&broker, &home);
        assert!(said.contains("the keychain is locked"), "{said}");
    }
    assert_eq!(calls(&home).len(), 1);
    Ok(())
}

/// Asks for one value in `count` chats at the same moment, and what each was told.
fn at_once(home: &Path, count: usize) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let chats: Result<Vec<_>, _> = (0..count).map(|_| chat(home)).collect();
    let asked: Vec<_> = chats?
        .into_iter()
        .map(|chat| {
            let home = home.to_owned();
            crate::threads::spawn(move || refusal(&chat, &home))
        })
        .collect();
    let said = asked.into_iter().map(|one| one.join());
    said.map(|said| said.map_err(|_| "a chat panicked".into()))
        .collect()
}

/// Dies with twenty questions on the screen for twenty agents that need one secret: one that is
/// refused is one question, and those that are given a value never ask two at a time.
#[test]
fn twenty_agents_at_once_never_ask_two_at_a_time() -> TestResult {
    let home = home("api.github.com")?;
    std::fs::write(home.join("slow"), "")?;
    std::fs::write(home.join("denied"), "")?;
    for said in at_once(&home, 20)? {
        assert!(said.contains("User canceled the operation"), "{said}");
    }
    assert_eq!(calls(&home), ["find-generic-password"]);
    std::fs::remove_file(home.join("denied"))?;
    std::fs::remove_file(home.join(".yi/secrets.refused/db.pass"))?;
    for said in at_once(&home, 20)? {
        assert!(said.contains("18\\n\", stderr"), "{said}");
    }
    assert_eq!(calls(&home).len(), 21);
    assert!(!home.join("two").exists(), "two were asked at a time");
    Ok(())
}

/// Dies with every chat waiting for good on one that was stopped while the person was asked.
#[test]
fn a_reader_that_dies_holds_up_no_other() -> TestResult {
    let home = home("api.github.com")?;
    let (first, second) = (chat(&home)?, chat(&home)?);
    std::fs::write(home.join("asks"), "")?;
    let route = first.route("github.token");
    let stopped = crate::threads::spawn(move || get(&route));
    let begun = std::time::Instant::now();
    while !home.join("asked").exists() {
        assert!(begun.elapsed().as_secs() < 20, "the keychain was not asked");
        thread::sleep(std::time::Duration::from_millis(10));
    }
    drop(first);
    std::fs::remove_file(home.join("asks"))?;
    assert_eq!(
        second
            .spawn_command(FILL, &home, LIMIT, &never())?
            .stdout
            .trim(),
        "18"
    );
    assert!(begun.elapsed().as_secs() < 20, "it waited for the dead one");
    let _gone = stopped.join();
    Ok(())
}

/// Dies with a question nobody answered lost for good in every chat, or asked again and again
/// by agents while nobody is there, or with the person's own no taken back by their next words.
#[test]
fn an_unanswered_question_is_asked_again_once_the_person_writes() -> TestResult {
    let dir = scratch("secret-unanswered")?;
    let home = dir.join("home");
    remember(&home, "db.pass", None, None)?;
    std::fs::write(home.join("kept"), VALUE)?;
    // Another Yi runs all along, so none of these starts is a first one.
    let _runs = yi_runtime::secret::running(&home).ok_or("no lock")?;
    let refused = home.join(".yi/secrets.refused");
    std::fs::create_dir_all(&refused)?;
    std::fs::write(refused.join("db.pass"), "no answer in 100 seconds")?;
    std::fs::write(refused.join("aws.key"), "User canceled the operation")?;
    let broker = chat(&home)?;
    for _ in 0..2 {
        let said = refusal(&broker, &home);
        let when =
            "db.pass: no answer in 100 seconds. Yi may ask again once the person sends a message";
        assert!(said.contains(when), "{said}");
    }
    assert_eq!(calls(&home), Vec::<String>::new());
    let ask = serde_json::json!({"command": "printf %s {{secret:db.pass}}"});
    let faux = Worker::cassette(&dir, &[reply(Some(("bash", ask))), reply(None)])?;
    let mut command = crate::yi_bin::yi_command(&home);
    command.env("YI_SECURITY_CLI", FAKE_SECURITY);
    let model = ["--model", "faux/faux-1", "--faux", &faux, "--yolo"];
    let mut worker = Worker::spawn_from(command, &dir, &model)?;
    let session = session_id(&worker.new_session(&dir, serde_json::json!([]))?)?;
    worker.prompt(&session)?;
    let read = tool_result(&worker.settle()?)?;
    assert_eq!(read, ("{{secret:db.pass}}".to_owned(), false));
    assert!(refused.join("aws.key").exists(), "a no was taken back");
    Ok(())
}

/// Dies with an agent that waits longer than the limit for its turn to ask. The limit is Yi's own,
/// so this takes its hundred seconds.
#[test]
#[ignore = "tier-2 journey: `just journeys`"]
fn waiting_to_ask_counts_within_the_limit() -> TestResult {
    let home = home("api.github.com")?;
    let waits = chat(&home)?;
    std::fs::create_dir_all(home.join(".yi/secrets.refused"))?;
    let other = std::fs::File::create(home.join(".yi/secrets.refused/.lock"))?;
    other.lock()?;
    let freed = crate::threads::spawn(move || {
        thread::sleep(std::time::Duration::from_secs(125));
        drop(other);
    });
    let begun = std::time::Instant::now();
    let said = refusal(&waits, &home);
    let took = begun.elapsed().as_secs();
    assert!(said.contains("no answer in 100 seconds"), "{said}");
    assert!((95..115).contains(&took), "{took} s");
    assert_eq!(calls(&home), Vec::<String>::new());
    freed.join().map_err(|_| "panicked".into())
}

/// Dies with a name dropped because this process has no keychain to look in.
#[test]
fn a_missing_keychain_drops_no_name() -> TestResult {
    let home = home("api.github.com")?;
    std::fs::write(home.join("no-keychain"), "")?;
    let said = refusal(&chat(&home)?, &home);
    assert!(
        said.contains("A default keychain could not be found"),
        "{said}"
    );
    assert_eq!(chat(&home)?.names()?.len(), 3);
    Ok(())
}

/// Dies with a name the keychain does not hold offered to the model in every chat to come.
#[test]
fn a_name_the_keychain_does_not_hold_is_dropped() -> TestResult {
    let home = home("api.github.com")?;
    std::fs::remove_file(home.join("kept"))?;
    let broker = chat(&home)?;
    let said = refusal(&broker, &home);
    assert!(said.contains("db.pass is not in the keychain"), "{said}");
    assert_eq!(broker.names()?.len(), 2);
    assert_eq!(chat(&home)?.names()?.len(), 2);
    assert_eq!(calls(&home).len(), 1);
    Ok(())
}

/// Dies with a value the tool's own line reads as something else, or gives back as its digits.
#[test]
fn every_value_comes_back_as_it_was_given() -> TestResult {
    let long = "ü".repeat(512);
    for value in [
        r#"a "b" 'c' \d \" #e"#,
        "erste\nzweite",
        "größe-ключ-🔑",
        "c3b6",
        "yi-hex:c3b6",
        long.as_str(),
    ] {
        let home = Scratch::new("yi-secret-whole")?;
        let kept = crate::secret_verbs::add(&home, "DB:pass_1-x", value)?;
        assert!(kept.status.success(), "{kept:?}");
        let command = "cat <<'E' | od -An -v -tx1 | tr -d ' \n'\n{{secret:DB:pass_1-x}}\nE";
        let read = chat(&home)?.spawn_command(command, &home, LIMIT, &never())?;
        let hex = yi_types::pairing::hex(value.as_bytes());
        assert_eq!(read.stdout.trim(), format!("{hex}0a"), "{value}");
    }
    Ok(())
}
