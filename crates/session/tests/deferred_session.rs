use std::error::Error;

use yi_session::{CreateOptions, JsonlRepo, SessionRepo, lock_session};
use yi_types::message::{AgentMessage, UserContent};

#[path = "../../types/tests/support/scratch.rs"]
mod scratch;
use scratch::Scratch;

type TestResult = Result<(), Box<dyn Error>>;

fn repo() -> Result<(Scratch, JsonlRepo), Box<dyn Error>> {
    let dir = Scratch::new("yi-session-deferred")?;
    let repo = JsonlRepo::new(dir.to_path_buf(), "/work");
    Ok((dir, repo))
}

fn said(text: &str) -> AgentMessage {
    AgentMessage::user_input(UserContent::Text(text.to_owned()), 0)
}

/// Dies if a session nobody typed into ever reaches disk: that is the blank untitled conversation
/// every launch used to leave behind.
#[test]
fn nothing_is_written_before_input() -> TestResult {
    let (_dir, mut repo) = repo()?;
    let session = repo.create_deferred(CreateOptions::default())?;
    let id = lock_session(&session).metadata().id.clone();
    assert!(
        repo.open(&id).is_err(),
        "a session with no input has no file to open"
    );
    assert_eq!(
        repo.list()?.len(),
        0,
        "a session with no input is not a conversation"
    );
    Ok(())
}

/// Dies with the first input lost, a second file, or a different id: the first message is what
/// makes the conversation and it keeps the id the pane already holds.
#[test]
fn the_first_input_writes_the_conversation() -> TestResult {
    let (_dir, mut repo) = repo()?;
    let session = repo.create_deferred(CreateOptions::default())?;
    let id = lock_session(&session).metadata().id.clone();
    lock_session(&session).append_message("main", said("deploy the fix"))?;
    let path = repo
        .materialize(&session)?
        .ok_or("the first input writes the file")?;
    assert!(path.is_file());
    let reopened = repo.open(&id)?;
    assert!(
        lock_session(&reopened).holds_user_message()?,
        "the message is in the file"
    );
    assert_eq!(lock_session(&reopened).metadata().id, id);
    assert!(
        repo.materialize(&session)?.is_none(),
        "a later input appends to that file"
    );
    assert_eq!(repo.list()?.len(), 1);
    Ok(())
}
