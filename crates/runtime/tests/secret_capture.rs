use std::error::Error;
use std::sync::Arc;

use crate::faux_model::faux_model;
use yi_ai::faux::{faux_assistant_message, faux_text};
use yi_loop::ExecutionMode;
use yi_runtime::{AgentSession, ProviderStream, SessionConfig};
use yi_types::message::{AgentMessage, StopReason, UserContent};
use yi_types::secret::Custody;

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

/// Pastes a GitHub token into a session whose user answers the consent ask with `answer`, and
/// returns the custody the broker recorded for it.
async fn custody_after(
    mode: yi_runtime::PermissionMode,
    answer: yi_runtime::AskOutcome,
) -> Result<Custody, Box<dyn Error>> {
    let root = std::env::temp_dir().join(format!(
        "yi-secret-consent-{mode:?}-{}-{}",
        std::process::id(),
        matches!(answer, yi_runtime::AskOutcome::Reject)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;
    let provider = Arc::new(ProviderStream::new(None));
    provider.queue_faux(vec![faux_assistant_message(
        vec![faux_text("done")],
        StopReason::Stop,
    )]);
    let asker: yi_runtime::Asker = Arc::new(move |_ask| answer);
    let broker = Arc::new(yi_runtime::permission::PermissionBroker::new(
        mode,
        root.clone(),
        Vec::new(),
        Some(asker),
        tokio::sync::broadcast::channel(8).0,
    ));
    let mut session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        Arc::clone(&provider),
    );
    yi_runtime::attach_runtime(
        &mut session,
        yi_runtime::RuntimeWiring {
            lsp: None,
            provider,
            system_prompt: "sys".to_owned(),
            tool_execution: ExecutionMode::Sequential,
            cwd: root.clone(),
            home: root.join("home"),
            lane_slots: 1,
            broker: Some(broker),
            tools: Arc::new(yi_tools::builtin_tools),
            depth: 0,
            max_depth: 1,
            rlm_dir: root.join("rlm"),
            summarizer: None,
            exits_idle: false,
            advisor: None,
            plan_stale_turns: None,
            plans_dir: Some(root.join("plans")),
            parent_link: None,
            wall: yi_runtime::Wall::default(),
            auto_background: None,
            deadline: None,
            kernel_prewarm: false,
            mcp_read: None,
            sessions_dir: None,
            compact: Default::default(),
            kernels: yi_runtime::fetch::KernelServiceMap::new(),
            family_dir: None,
        },
    );
    session.set_secret_broker(crate::yi_bin::secret_broker(&root)?);
    session.prompt_message(AgentMessage::user_input(
        UserContent::Text(format!("use ghp_{} for github", "b".repeat(36))),
        0,
    ))?;
    session.wait_idle().await;
    let routes = session.secret_broker()?.routes()?;
    let custody = routes
        .values()
        .next()
        .map(|entry| entry.custody)
        .ok_or("the pasted token was never stored")?;
    drop(session);
    let _ = std::fs::remove_dir_all(&root);
    Ok(custody)
}

#[tokio::test]
async fn a_pasted_token_is_spendable_only_after_the_user_says_yes() -> Result<(), Box<dyn Error>> {
    let previous = std::env::var_os("HOME");
    use yi_runtime::AskOutcome::{AllowOnce, Reject};
    use yi_runtime::PermissionMode::{Ask, Auto};
    let denied = custody_after(Ask, Reject).await?;
    let granted = custody_after(Ask, AllowOnce).await?;
    let unasked = custody_after(Auto, AllowOnce).await?;
    if let Some(previous) = previous {
        unsafe { std::env::set_var("HOME", previous) };
    }
    assert_eq!(denied, Custody::Never);
    assert_eq!(granted, Custody::Wire);
    assert_eq!(
        unasked,
        Custody::Never,
        "auto asks nobody, so nobody said yes"
    );
    Ok(())
}

/// Fails closed: a token the broker cannot hold must not travel on to the model in the prompt.
#[tokio::test]
async fn a_pasted_token_is_refused_when_the_broker_is_gone() -> Result<(), Box<dyn Error>> {
    let home = std::env::temp_dir().join(format!("yi-secret-gone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home)?;
    let provider = Arc::new(ProviderStream::new(None));
    let session = AgentSession::new(
        SessionConfig {
            system_prompt: "sys".to_owned(),
            model: faux_model(128_000),
            thinking_level: None,
            tool_execution: ExecutionMode::Sequential,
        },
        provider,
    );
    let broker = crate::yi_bin::secret_broker(&home)?;
    let pid = broker.pid()?;
    session.set_secret_broker(broker);
    #[expect(
        clippy::disallowed_methods,
        reason = "ends the broker child the way an OOM kill would"
    )]
    let killed = std::process::Command::new("kill")
        .arg(pid.to_string())
        .status()?;
    assert!(killed.success());
    while session.secret_broker()?.names().is_ok() {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let prompt = session.prompt_message(AgentMessage::user_input(
        UserContent::Text(format!("use ghp_{} for github", "c".repeat(36))),
        0,
    ));
    assert!(
        matches!(prompt, Err(yi_runtime::SessionError::SecretUnsafe(_))),
        "{prompt:?}"
    );
    let _ = std::fs::remove_dir_all(&home);
    Ok(())
}
