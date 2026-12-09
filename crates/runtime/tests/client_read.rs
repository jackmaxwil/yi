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

fn read(resolver: &Resolver, asked: Value) -> Result<AcpReadResult, String> {
    read_for_client(resolver, &asked)
}

fn at(resolver: &Resolver, address: &str) -> Result<AcpReadResult, String> {
    read(resolver, json!({ "address": address }))
}

/// The resolver `attach_runtime` hands each role reads the file, lists the folder, and refuses a
/// walled path by its rule; a reader's write wall changes nothing a read can see.
#[tokio::test]
async fn every_role_reads_through_its_own_wall_or_refuses_by_name() -> TestResult {
    let root = Scratch::new("yi-client-read-roles")?;
    let ws = root.join("ws");
    std::fs::create_dir_all(ws.join("secret"))?;
    std::fs::write(ws.join("notes.txt"), "notes\n")?;
    std::fs::write(ws.join("secret/key.txt"), "hunter2\n")?;
    let walls = [
        ("root", 0, Wall::default()),
        (
            "reader",
            1,
            Wall {
                deny_write: vec![ws.clone()],
                ..Wall::default()
            },
        ),
        ("worker", 1, Wall::default()),
        (
            "walled",
            0,
            Wall {
                deny_read: vec![ws.join("secret")],
                ..Wall::default()
            },
        ),
    ];
    for (role, depth, wall) in walls {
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
        let wiring = yi_runtime::RuntimeWiring {
            cwd: ws.clone(),
            depth,
            wall,
            ..crate::wiring::root_wiring(provider, &root)
        };
        let host = yi_runtime::attach_runtime(&mut session, wiring);
        let resolver = host.resolver().ok_or("attach_runtime set no resolver")?;
        assert_eq!(
            at(&resolver, "local://notes.txt")?.text,
            "notes\n",
            "{role}"
        );
        let (listed, secret) = (
            at(&resolver, "local://.")?,
            at(&resolver, "local://secret/key.txt"),
        );
        if role == "walled" {
            let refused = secret.err().ok_or("the walled read was served")?;
            assert!(refused.contains("deny_read"), "{role}: {refused}");
            let row = "[… 1 of 2 entries listed · this session's deny_read covers the rest, and no call reaches them this run]";
            assert_eq!(listed.text, format!("notes.txt\n{row}"), "{role}");
        } else {
            assert_eq!(secret?.text, "hunter2\n", "{role}");
            assert_eq!(listed.text, "secret/\nnotes.txt", "{role}");
        }
    }
    Ok(())
}

/// Every spelling of a read-walled file or folder is refused with its reason and never its bytes:
/// dot segments, doubled slashes, a parent hop, an absolute path, case, and a link to it or above it.
#[test]
fn a_walled_path_is_refused_under_every_spelling() -> TestResult {
    let ws = Scratch::new("yi-client-read-spellings")?;
    std::fs::create_dir_all(ws.join("secret"))?;
    std::fs::create_dir_all(ws.join("sub"))?;
    std::fs::write(ws.join("secret/key.txt"), "hunter2\n")?;
    std::os::unix::fs::symlink(ws.join("secret/key.txt"), ws.join("link.txt"))?;
    std::os::unix::fs::symlink(ws.join("secret"), ws.join("door"))?;
    let wall = Wall {
        deny_read: vec![ws.join("secret")],
        ..Wall::default()
    };
    let resolver = Resolver::new(ws.to_path_buf(), wall);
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
        "local://secret/",
        "local://secret",
        "local://door/",
        absolute.as_str(),
    ] {
        let refused = at(&resolver, spelling)
            .err()
            .ok_or(format!("{spelling} was served"))?;
        let named = ["deny_read", "outside the workspace", "not found"];
        assert!(
            !refused.contains("hunter2") && named.iter().any(|why| refused.contains(why)),
            "{spelling}: {refused}"
        );
    }
    Ok(())
}

/// One byte under the 51,200-byte cap and at it a file is whole; one byte over, and on a recorded
/// 73,488 B traceback, it carries the model's cut row and `next` reads exactly the rest.
#[test]
fn a_file_at_the_cap_is_whole_and_past_it_is_cut_and_pages_on() -> TestResult {
    const CAP: usize = 50 * 1024;
    let ws = Scratch::new("yi-client-read-cap")?;
    let resolver = Resolver::new(ws.to_path_buf(), Wall::default());
    for body in ["x".repeat(CAP - 1), "x".repeat(CAP)] {
        std::fs::write(ws.join("whole.txt"), &body)?;
        let whole = at(&resolver, "local://whole.txt")?;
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
        let first = at(&resolver, &format!("local://{name}"))?;
        let row = format!(
            "[\u{2026} {kept} of {} bytes shown \u{b7} unpaged local cap 51200 bytes \u{b7} read local://{name} with offset={} and limit to page on]",
            body.len(),
            kept + 1
        );
        let head = body.get(..kept).ok_or("kept is a char boundary")?;
        assert_eq!(first.text, format!("{head}\n{row}"), "{name}");
        let next = first.next.ok_or(format!("{name}: no next"))?;
        assert_eq!(next, u64::try_from(kept + 1)?, "{name}");
        let rest = read(
            &resolver,
            json!({ "address": format!("local://{name}"), "offset": next }),
        )?;
        assert_eq!((format!("{head}{}", rest.text), rest.next), (body, None));
    }
    Ok(())
}

/// Sixty first reads of one new file at once each get the whole file, and none of them is a row
/// in the fetch log, which records what the agent itself has read.
#[test]
fn sixty_reads_of_one_new_file_all_succeed_and_log_nothing() -> TestResult {
    let ws = Scratch::new("yi-client-read-threads")?;
    let resolver = Arc::new(Resolver::new(ws.to_path_buf(), Wall::default()));
    let body = "fresh\u{e9}\n".repeat(400);
    std::fs::write(ws.join("new.txt"), &body)?;
    let barrier = Arc::new(Barrier::new(60));
    let reads = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..60)
            .map(|_| {
                let (resolver, barrier) = (Arc::clone(&resolver), Arc::clone(&barrier));
                scope.spawn(move || {
                    barrier.wait();
                    at(&resolver, "local://new.txt")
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
    assert!(resolver.log().records().is_empty());
    Ok(())
}
