//! The files a chat's own calls wrote, as its "Changes 3" button and the Environment count them.

use std::error::Error;

use yd_core::ids::{Millis, ThreadId};
use yd_core::reduce::threads::{Thread, Workdir};
use yd_core::reduce::turns::{CallId, ToolCall, ToolState};

use super::super::environment::written;

/// Dies with an edit of several files counted as one or as none, or a file counted twice, by
/// its whole path and by its place in the folder. The shapes are those of real sessions.
#[test]
fn each_file_an_edit_or_a_write_names_is_counted_once() -> Result<(), Box<dyn Error>> {
    let calls = [
        ("edit", r#"{"patch": "[README.md]\nPUT >$:\n+[docs]"}"#),
        (
            "edit",
            r#"{"patch": "[src/a.rs#1F2E]\nCUT 1\n[/work/lane/src/b.rs#77AA]\nPUT 2:\n+x"}"#,
        ),
        (
            "write",
            r#"{"path": "/work/tally/src/a.rs", "content": "x"}"#,
        ),
        (
            "write",
            r#"{"path": "/work/tally-two/c.rs", "content": "x"}"#,
        ),
        ("read", r#"{"path": "src/d.rs"}"#),
    ];
    let mut thread = Thread::new(ThreadId::new("t"));
    thread.cwd = "/work/tally".into();
    thread.workdir = Some(Workdir {
        cwd: "/work/lane".into(),
        lane: None,
    });
    for (at, (name, args)) in (0..).zip(calls) {
        let id = CallId::new(format!("c{at}"));
        let call = ToolCall {
            id: id.clone(),
            name: name.into(),
            args: args.parse()?,
            state: ToolState::Done,
            ended: Some(Millis(at)),
            ..ToolCall::default()
        };
        thread.transcript.tools.insert(id, call);
    }
    let files = ["/work/tally-two/c.rs", "src/a.rs", "src/b.rs", "README.md"];
    assert_eq!(written(&thread), files, "newest first");
    Ok(())
}
