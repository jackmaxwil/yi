use std::error::Error;
use std::sync::Arc;

use crate::faux_model::faux_model;
use yi_ai::faux::{faux_assistant_message, faux_text};
use yi_loop::ExecutionMode;
use yi_runtime::{AgentSession, ProviderStream, SessionConfig};
use yi_types::message::{AgentMessage, StopReason, UserContent};

#[tokio::test]
async fn a_pasted_token_is_masked_before_the_model_sees_it() -> Result<(), Box<dyn Error>> {
    let home = std::env::temp_dir().join(format!("yi-secret-capture-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home)?;
    let previous = std::env::var_os("HOME");
    unsafe { std::env::set_var("HOME", &home) };

    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![faux_assistant_message(
        vec![faux_text("done")],
        StopReason::Stop,
    )]);
    let session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        provider,
    );
    session.set_secret_broker(crate::yi_bin::secret_broker(&home)?);
    session.prompt_message(AgentMessage::user_input(
        UserContent::Text(format!("use ghp_{} for github", "a".repeat(36))),
        0,
    ))?;
    session.wait_idle().await;
    let rendered = format!("{:?}", session.messages());
    assert!(rendered.contains("{{secret:github.token}}"), "{rendered}");
    assert!(
        !rendered.contains(&format!("ghp_{}", "a".repeat(36))),
        "{rendered}"
    );
    drop(session);
    if let Some(previous) = previous {
        unsafe { std::env::set_var("HOME", previous) };
    }
    let _ = std::fs::remove_dir_all(&home);
    Ok(())
}
