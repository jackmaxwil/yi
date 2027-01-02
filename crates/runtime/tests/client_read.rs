//! `_yi/read`'s runtime half: a far client reads an address through the session's own resolver,
//! under that session's wall, with the cut rows the model reads.
use std::error::Error;
use std::sync::{Arc, Barrier};

use serde_json::{Value, json};
use yi_runtime::Wall;
use yi_runtime::fetch::{Resolver, read_for_client};
use yi_types::acp_method::AcpReadResult;

use crate::scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

/// A far client of one workspace: its resolver, and a broker with no rules judging each read.
struct Client {
    resolver: Arc<Resolver>,
    broker: yi_runtime::PermissionBroker,
}

impl Client {
    fn new(ws: &std::path::Path, wall: Wall) -> Self {
        Self::of(Arc::new(Resolver::new(ws.to_path_buf(), wall)), ws)
    }

    fn of(resolver: Arc<Resolver>, ws: &std::path::Path) -> Self {
        let (events, _events) = tokio::sync::broadcast::channel(8);
        let mode = yi_runtime::PermissionMode::Auto;
        let broker =
            yi_runtime::PermissionBroker::new(mode, ws.to_path_buf(), Vec::new(), None, events);
        Self { resolver, broker }
    }

    fn read(&self, asked: Value) -> Result<AcpReadResult, String> {
        read_for_client(&self.resolver, &asked, Some(&self.broker))
    }

    fn at(&self, address: &str) -> Result<AcpReadResult, String> {
        self.read(json!({ "address": address }))
    }
}

/// A session wired as `yi` wires one; a child is linked to `parent`'s host as a spawn links it.
fn wired(
    root: &Scratch,
    wall: Wall,
    parent: Option<&Arc<yi_runtime::SubagentHost>>,
) -> Arc<yi_runtime::SubagentHost> {
    let provider = Arc::new(yi_runtime::ProviderStream::new(None));
    let mut session = yi_runtime::AgentSession::new(
        yi_runtime::SessionConfig {
            system_prompt: String::new(),
            model: crate::faux_model::faux_model(128_000),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        },
        Arc::clone(&provider),
    );
    let link = parent.map(|host| yi_runtime::ParentLink {
        child_name: "child".to_owned(),
        host: Arc::downgrade(host),
        supervises: false,
    });
    let wiring = yi_runtime::RuntimeWiring {
        lsp: None,
        cwd: root.join("ws"),
        depth: u8::from(link.is_some()),
        parent_link: link,
        wall,
        ..crate::wiring::root_wiring(provider, root)
    };
    yi_runtime::attach_runtime(&mut session, wiring)
}

/// Each role's resolver, built by `attach_runtime` as `yi` builds it (a reader and a worker as
/// children of the root's host), reads the file and folder or refuses a walled path by its rule.
#[tokio::test]
async fn every_role_reads_through_its_own_wall_or_refuses_by_name() -> TestResult {
    let root = Scratch::new("yi-client-read-roles")?;
    let ws = root.join("ws");
    std::fs::create_dir_all(ws.join("secret"))?;
    std::fs::write(ws.join("notes.txt"), "notes\n")?;
    std::fs::write(ws.join("secret/key.txt"), "hunter2\n")?;
    std::fs::create_dir_all(root.join("home/.yi"))?;
    std::fs::write(root.join("home/.yi/daemon.worker.log"), "one\n")?;
    let parent = wired(&root, Wall::default(), None);
    let reader = Wall {
        deny_write: vec![ws.clone()],
        ..Wall::default()
    };
    let walled = Wall {
        deny_read: vec![ws.join("secret")],
        ..Wall::default()
    };
    let roles = [
        ("root", Arc::clone(&parent)),
        ("reader", wired(&root, reader, Some(&parent))),
        ("worker", wired(&root, Wall::default(), Some(&parent))),
        ("walled", wired(&root, walled, None)),
    ];
    for (role, host) in roles {
        let client = Client::of(
            host.resolver().ok_or("attach_runtime set no resolver")?,
            &ws,
        );
        assert_eq!(client.at("local://notes.txt")?.text, "notes\n", "{role}");
        let (listed, secret) = (client.at("local://.")?, client.at("local://secret/key.txt"));
        if role == "walled" {
            let refused = secret.err().ok_or("the walled read was served")?;
            assert!(refused.contains("deny_read"), "{role}: {refused}");
            let row = "[… 1 of 2 entries listed · 1 behind this session's deny_read or the read gate (a key store, the workspace .git, a device); no call lists them this run]";
            assert_eq!(listed.text, format!("notes.txt\n{row}"), "{role}");
        } else {
            assert_eq!(secret?.text, "hunter2\n", "{role}");
            assert_eq!(listed.text, "secret/\nnotes.txt", "{role}");
        }
        // The host's log, containers and services are a paired client's panes: its read opens
        // them in every role, and the model's own read of them is refused by the same resolver.
        for address in ["log://worker", "docker://containers", "service://yi"] {
            client.at(address)?;
            let own = client.resolver.fetch(&address.parse()?);
            let refused = own.err().ok_or("the model's read was served")?.to_string();
            assert!(
                refused.contains("served to a paired client only"),
                "{role}: {refused}"
            );
        }
        // The Yi serving this read is a running daemon whether or not launchd started it.
        let own = format!("{}\t0\tyi.serve", std::process::id());
        let services = client.at("service://yi")?.text;
        assert!(
            services.lines().any(|line| line == own),
            "{role}: {services}"
        );
        let log = client.at("log://worker")?.text;
        assert_eq!(
            log, "log worker · daemon.worker.log · 4 bytes\none\n",
            "{role}"
        );
    }
    Ok(())
}

/// Every spelling of a walled file or folder, and of the workspace `.git`, is refused and names
/// nothing behind it; the workspace listing counts both and names neither.
#[test]
fn a_walled_path_is_refused_under_every_spelling() -> TestResult {
    let ws = Scratch::new("yi-client-read-spellings")?;
    crate::git_lane::git(&ws, &["init", "-q"])?;
    for dir in ["secret", "sub", "pub"] {
        std::fs::create_dir_all(ws.join(dir))?;
    }
    std::fs::write(ws.join("secret/key.txt"), "hunter2\n")?;
    std::os::unix::fs::symlink(ws.join("secret/key.txt"), ws.join("link.txt"))?;
    std::os::unix::fs::symlink(ws.join("secret"), ws.join("door"))?;
    std::os::unix::fs::symlink(ws.join("secret"), ws.join("pub/door"))?;
    std::os::unix::fs::symlink(ws.join("sub"), ws.join("alias"))?;
    let wall = Wall {
        deny_read: vec![ws.join("secret")],
        ..Wall::default()
    };
    let client = Client::new(&ws, wall);
    let absolute = format!("local://{}/secret/key.txt", ws.display());
    for spelling in [
        "local://secret/key.txt",
        "local://./secret/key.txt",
        "local://secret/./key.txt",
        "local://secret//key.txt",
        "local://sub/../secret/key.txt",
        "local://SECRET/key.txt",
        "local://link.txt",
        "local://door/key.txt",
        "local://pub/door/key.txt",
        "local://secret/",
        "local://secret",
        "local://SECRET/",
        "local://door/",
        "local://pub/door/",
        "local://.git/",
        "local://.git",
        "local://.GIT/",
        "local://.git/HEAD",
        "local://sub/../.git/",
        absolute.as_str(),
    ] {
        let refused = client
            .at(spelling)
            .err()
            .ok_or(format!("{spelling} was served"))?;
        let behind = ["hunter2", "objects/", "refs/", "\nkey.txt", "description"];
        assert!(
            !behind.iter().any(|name| refused.contains(name)),
            "{spelling}: {refused}"
        );
    }
    let row = "[… 3 of 7 entries listed · 4 behind this session's deny_read or the read gate (a key store, the workspace .git, a device); no call lists them this run]";
    let listed = client.at("local://.")?.text;
    assert_eq!(listed, format!("alias/\npub/\nsub/\n{row}"));
    let unnamed = client
        .read(json!({ "address": 7 }))
        .err()
        .ok_or("no address was served")?;
    assert!(unnamed.contains("\"address\""), "{unnamed}");
    Ok(())
}

/// Opening a named pipe waits for a writer that never comes, so a read refuses one before it
/// opens it and says why, where the open had held the request and its thread for good.
#[test]
fn a_named_pipe_is_refused_before_it_is_opened() -> TestResult {
    let ws = Scratch::new("yi-client-read-pipe")?;
    let made = yi_tools::keyless_command("mkfifo")
        .arg(ws.join("pipe"))
        .status()?;
    assert!(made.success());
    let client = Client::new(&ws, Wall::default());
    let (answered, answer) = std::sync::mpsc::channel();
    crate::threads::spawn(move || answered.send(client.at("local://pipe")));
    let waited = answer.recv_timeout(std::time::Duration::from_secs(10));
    let refused = (waited.map_err(|_| "the read of a pipe never answered")?)
        .err()
        .ok_or("the pipe was read")?;
    assert!(refused.contains("not a regular file"), "{refused}");
    crate::git_lane::git(&ws, &["init", "-q"])?;
    let made = yi_tools::keyless_command("mkfifo")
        .arg(ws.join(".git/pipe"))
        .status()?;
    assert!(made.success());
    let resolver = Resolver::new(ws.to_path_buf(), Wall::default());
    let guarded = resolver
        .fetch(&"local://.git/pipe".parse()?)
        .err()
        .ok_or("a .git pipe was read")?;
    assert!(
        guarded.to_string().contains("protected path"),
        "the gate speaks first: {guarded}"
    );
    Ok(())
}

/// One byte under the 51,200-byte cap and at it a file is whole; one byte over, and on a recorded
/// 73,488 B traceback, it carries the model's cut row and `next` reads exactly the rest.
#[test]
fn a_file_at_the_cap_is_whole_and_past_it_is_cut_and_pages_on() -> TestResult {
    const CAP: usize = 50 * 1024;
    let ws = Scratch::new("yi-client-read-cap")?;
    let client = Client::new(&ws, Wall::default());
    for body in ["x".repeat(CAP - 1), "x".repeat(CAP)] {
        std::fs::write(ws.join("whole.txt"), &body)?;
        let whole = client.at("local://whole.txt")?;
        assert_eq!((whole.text.len(), whole.next), (body.len(), None));
    }
    let trace = include_str!("../../tools/tests/fixtures/view/recursion-traceback.txt");
    let wide = format!("a{}", "\u{e9}".repeat(CAP / 2));
    for (name, body) in [
        ("past.txt", "x".repeat(CAP + 1)),
        ("wide.txt", wide),
        ("trace.txt", trace.to_owned()),
    ] {
        std::fs::write(ws.join(name), &body)?;
        let kept = body.floor_char_boundary(CAP);
        let first = client.at(&format!("local://{name}"))?;
        let row = format!(
            "[\u{2026} {kept} of {} bytes shown \u{b7} unpaged local cap 51200 bytes \u{b7} read local://{name} with offset={} and limit to page on]",
            body.len(),
            kept + 1
        );
        let head = body.get(..kept).ok_or("kept is a char boundary")?;
        assert_eq!(first.text, format!("{head}\n{row}"), "{name}");
        let next = first.next.ok_or(format!("{name}: no next"))?;
        assert_eq!(next, u64::try_from(kept + 1)?, "{name}");
        let rest = client.read(json!({ "address": format!("local://{name}"), "offset": next }))?;
        assert_eq!((format!("{head}{}", rest.text), rest.next), (body, None));
    }
    Ok(())
}

/// An offset with no limit reads at most the 51,200-byte cap, where a 33 MiB file came back whole:
/// at the cap from offset 2 the rest is whole, one past it the read is cut and names the cap.
#[test]
fn an_offset_with_no_limit_is_held_to_the_cap() -> TestResult {
    const CAP: usize = 50 * 1024;
    let ws = Scratch::new("yi-client-read-offset")?;
    let client = Client::new(&ws, Wall::default());
    let from = |name: &str| json!({ "address": format!("local://{name}"), "offset": 2 });
    std::fs::write(ws.join("at.txt"), "x".repeat(CAP + 1))?;
    let whole = client.read(from("at.txt"))?;
    assert_eq!((whole.text.len(), whole.next), (CAP, None));
    std::fs::write(ws.join("past.txt"), "x".repeat(CAP + 2))?;
    let cut = client.read(from("past.txt"))?;
    let row = "[… 51200 bytes shown from offset 2 · an offset with no limit reads at most 51200 bytes · read local://past.txt with offset=51202 and limit to page on]";
    assert_eq!(cut.text, format!("{}\n{row}", "x".repeat(CAP)));
    assert_eq!(cut.next, Some(51_202));
    Ok(())
}

/// A folder past the cap is cut at an entry, never inside a name, and its row's offset reads on.
#[test]
fn a_folder_past_the_cap_is_cut_between_names() -> TestResult {
    let ws = Scratch::new("yi-client-read-folder-cap")?;
    for n in 0..1000 {
        std::fs::write(ws.join(format!("{n:0>59}x")), "")?;
    }
    let client = Client::new(&ws, Wall::default());
    let first = client.at("local://.")?;
    let (names, row) = first.text.rsplit_once('\n').ok_or("no cut row")?;
    assert!(names.lines().all(|name| name.len() == 60), "{row}");
    assert!(
        row.starts_with("[… ") && row.contains("unpaged local cap 51200 bytes"),
        "{row}"
    );
    let asked = json!({ "address": "local://.", "offset": first.next, "limit": 60 });
    assert_eq!(
        client.read(asked)?.text.lines().next().map(str::len),
        Some(60)
    );
    Ok(())
}

/// Sixty first reads of one new file at once each get the whole file, and none of them is a row
/// in the fetch log, which records what the agent itself has read.
#[test]
fn sixty_reads_of_one_new_file_all_succeed_and_log_nothing() -> TestResult {
    let ws = Scratch::new("yi-client-read-threads")?;
    let client = Client::new(&ws, Wall::default());
    let body = "fresh\u{e9}\n".repeat(400);
    std::fs::write(ws.join("new.txt"), &body)?;
    let barrier = Arc::new(Barrier::new(60));
    let reads = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..60)
            .map(|_| {
                let (client, barrier) = (&client, Arc::clone(&barrier));
                scope.spawn(move || {
                    barrier.wait();
                    client.at("local://new.txt")
                })
            })
            .collect();
        threads
            .into_iter()
            .map(|thread| thread.join())
            .collect::<Vec<_>>()
    });
    for read in reads {
        let read = read.map_err(|_| "a reader thread panicked")??;
        assert_eq!(read.text, body);
    }
    assert!(client.resolver.log().records().is_empty());
    Ok(())
}

/// A user's deny rule binds a far client's read as it binds the model's `read` call: the client
/// is refused by the rule's name, where `_yi/read` had gone straight to the resolver.
#[test]
fn a_users_deny_rule_binds_a_client_read() -> TestResult {
    use yi_runtime::{ConfigRule, ConfigRuleAction, PermissionBroker, PermissionMode};
    let ws = Scratch::new("yi-client-read-rules")?;
    std::fs::write(ws.join(".env"), "TOKEN=hunter2\n")?;
    std::fs::write(ws.join("notes.txt"), "notes\n")?;
    let rule = ConfigRule::new("read", "*.env", ConfigRuleAction::Deny)?;
    let (events, _events) = tokio::sync::broadcast::channel(8);
    let cwd = ws.to_path_buf();
    let broker = PermissionBroker::new(PermissionMode::Auto, cwd, vec![rule], None, events);
    let resolver = Resolver::new(ws.to_path_buf(), Wall::default());
    let ask =
        |address: &str| read_for_client(&resolver, &json!({ "address": address }), Some(&broker));
    let refused = ask("local://.env")
        .err()
        .ok_or("the denied file was served")?;
    let named = refused.contains("denied by configured rule `*.env`");
    assert!(named && !refused.contains("hunter2"), "{refused}");
    assert_eq!(ask("local://notes.txt")?.text, "notes\n");
    Ok(())
}

/// A client read never asks: an ask rule refuses it by name, so no "always" a client gives can
/// unlock the model's read, which still asks; it had asked the client and kept its "always".
#[test]
fn an_ask_rule_refuses_a_client_read_and_the_models_read_still_asks() -> TestResult {
    use std::sync::atomic::{AtomicU32, Ordering};
    use yi_runtime::{AskOutcome, Asker, ConfigRule, ConfigRuleAction, PermissionBroker};
    let ws = Scratch::new("yi-client-read-ask")?;
    std::fs::write(ws.join(".env"), "TOKEN=hunter2\n")?;
    let asked = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&asked);
    let asker: Asker = Arc::new(move |_: &yi_runtime::PermissionAsk<'_>| {
        counter.fetch_add(1, Ordering::SeqCst);
        AskOutcome::AllowAlways(0)
    });
    let rule = ConfigRule::new("read", "*.env", ConfigRuleAction::Ask)?;
    let (events, _events) = tokio::sync::broadcast::channel(8);
    let mode = yi_runtime::PermissionMode::Ask;
    let broker = PermissionBroker::new(mode, ws.to_path_buf(), vec![rule], Some(asker), events);
    let resolver = Resolver::new(ws.to_path_buf(), Wall::default());
    let asked_for = json!({ "address": "local://.env" });
    let refused = read_for_client(&resolver, &asked_for, Some(&broker));
    let refused = refused.err().ok_or("the asked file was served")?;
    assert!(
        refused.contains("`*.env`") && refused.contains("never asks"),
        "{refused}"
    );
    assert_eq!(asked.load(Ordering::SeqCst), 0, "the client read asked");
    let args = serde_json::Map::from_iter([("path".to_owned(), Value::from(".env"))]);
    let model =
        broker.decide_client_call("read", yi_tools::ToolKind::Read, false, "c1", &args, None);
    assert_eq!(
        asked.load(Ordering::SeqCst),
        1,
        "the model's read did not ask: {}",
        model.reason
    );
    Ok(())
}

/// A session with no permission broker serves nothing: a read nothing judged is refused by name.
#[test]
fn a_read_with_no_permission_broker_is_refused() -> TestResult {
    let ws = Scratch::new("yi-client-read-unbrokered")?;
    std::fs::write(ws.join("notes.txt"), "notes\n")?;
    let resolver = Resolver::new(ws.to_path_buf(), Wall::default());
    let asked = json!({ "address": "local://notes.txt" });
    let refused = read_for_client(&resolver, &asked, None)
        .err()
        .ok_or("an unjudged read was served")?;
    assert!(refused.contains("permission broker"), "{refused}");
    Ok(())
}
