//! A session's recap of the span since its last user message.
use crate::scratch;

use std::error::Error;
use std::sync::Arc;

use crate::faux_model::faux_model;
use scratch::Scratch;
use yi_ai::faux::{faux_assistant_message, faux_text};
use yi_loop::ExecutionMode;
use yi_runtime::{AgentSession, ProviderStream, SessionConfig};
use yi_session::{CreateOptions, JsonlRepo, SessionRepo};
use yi_types::message::{AgentMessage, StopReason};

fn config() -> SessionConfig {
    SessionConfig {
        system_prompt: "sys".to_owned(),
        model: faux_model(128_000),
        thinking_level: None,
        tool_execution: ExecutionMode::Sequential,
    }
}

async fn recapped(
    tag: &str,
    reply: AgentMessage,
) -> Result<(AgentSession, Scratch), Box<dyn Error>> {
    let root = Scratch::new(tag)?;
    let mut repo = JsonlRepo::new(root.to_path_buf(), format!("/tmp/{tag}"));
    let store = repo.create(CreateOptions {
        id: Some(tag.to_owned()),
        ..CreateOptions::default()
    })?;
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![
        faux_assistant_message(
            vec![faux_text("Edited the sidebar row and ran the tests.")],
            StopReason::Stop,
        ),
        reply,
    ]);
    let session = AgentSession::new(config(), provider);
    session.attach_store(Arc::clone(&store))?;
    session.prompt("why is the sidebar wrong")?;
    session.wait_idle().await;
    Ok((session, root))
}

/// Dies with the recap of the turn never asked for: the summarizer answers for the span.
#[tokio::test]
async fn a_finished_turn_gets_a_recap_of_the_work_since_the_last_message()
-> Result<(), Box<dyn Error>> {
    let (session, _root) = recapped(
        "yi-recap-e2e",
        faux_assistant_message(
            vec![faux_text(
                "Fixed the sidebar count and ran the tests; they pass.",
            )],
            StopReason::Stop,
        ),
    )
    .await?;
    let recap = yi_runtime::recap::recap_session(&session).await?;
    assert_eq!(
        recap.as_deref(),
        Some("Fixed the sidebar count and ran the tests; they pass.")
    );
    Ok(())
}

#[tokio::test]
async fn a_session_with_no_user_message_has_no_recap() -> Result<(), Box<dyn Error>> {
    let root = Scratch::new("yi-recap-empty")?;
    let mut repo = JsonlRepo::new(root.to_path_buf(), "/tmp/yi-recap-empty".to_owned());
    let store = repo.create(CreateOptions {
        id: Some("yi-recap-empty".to_owned()),
        ..CreateOptions::default()
    })?;
    let provider = Arc::new(ProviderStream::new(None));
    let session = AgentSession::new(config(), provider);
    session.attach_store(Arc::clone(&store))?;
    assert_eq!(yi_runtime::recap::recap_session(&session).await?, None);
    Ok(())
}

#[tokio::test]
async fn a_blank_recap_reply_is_an_error() -> Result<(), Box<dyn Error>> {
    let (session, _root) = recapped(
        "yi-recap-blank",
        faux_assistant_message(vec![faux_text("  \n ")], StopReason::Stop),
    )
    .await?;
    assert!(yi_runtime::recap::recap_session(&session).await.is_err());
    Ok(())
}
