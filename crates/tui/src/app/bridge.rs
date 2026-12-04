use std::collections::HashSet;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use tokio::sync::broadcast::error::RecvError;
use yi_runtime::{AgentSession, SubagentHost, lease::SHUTDOWN_GRACE, session::user_input};
use yi_types::event::AgentEvent;
use yi_types::mail::Delivery;
use yi_types::message::AgentMessage;

use super::{AskRequest, Command, UiEvent};
use crate::port::Reply;

const QUIT_GRACE: Duration = Duration::from_secs(3);

/// One bus into the UI queue, the parent's or a child's. A lagged receiver reports the gap
/// and keeps going, as the ACP forwarder does; only a closed bus or a gone UI ends it.
pub async fn forward(
    events: tokio::sync::broadcast::Receiver<AgentEvent>,
    child_id: Option<String>,
    ui: Sender<UiEvent>,
) {
    relay(events, child_id, ui, || None).await;
}

/// The root session's forwarder: after each event, a failed save of the conversation is shown.
/// Invariant: it subscribes before it is spawned, so the opening run's first events reach it.
fn forward_root(session: Arc<AgentSession>, ui: Sender<UiEvent>) -> impl Future<Output = ()> {
    let events = session.subscribe();
    async move {
        let said = || session.take_save_failure().map(crate::port::Reply::Notice);
        relay(events, None, ui, said).await;
    }
}

async fn relay(
    mut events: tokio::sync::broadcast::Receiver<AgentEvent>,
    child_id: Option<String>,
    ui: Sender<UiEvent>,
    then: impl Fn() -> Option<crate::port::Reply>,
) {
    loop {
        let ui_event = match events.recv().await {
            Ok(event) => match &child_id {
                None => UiEvent::Agent(event),
                Some(child_id) => UiEvent::Child {
                    child_id: child_id.clone(),
                    event,
                },
            },
            Err(RecvError::Lagged(dropped)) => {
                let whose = child_id.as_deref().unwrap_or("this session");
                UiEvent::Reply(crate::port::Reply::Notice(format!(
                    "the display fell {dropped} events behind {whose} and skipped them; the roster catches it up"
                )))
            }
            Err(RecvError::Closed) => break,
        };
        if ui.send(ui_event).is_err() {
            break;
        }
        if let Some(reply) = then()
            && ui.send(UiEvent::Reply(reply)).is_err()
        {
            break;
        }
    }
}

/// Starts a turn. Invariant: the UI learns of a start from `AgentStart`, so a second Enter
/// before it arrives meets a busy session; that text steers the run, never vanishes.
pub fn submit(session: &AgentSession, text: &str) -> Option<String> {
    submit_message(session, user_input(text))
}

fn submit_message(session: &AgentSession, message: AgentMessage) -> Option<String> {
    if session.prompt_message(message.clone()).is_ok() {
        return None;
    }
    // `wakes`: a run that ended since the refusal starts a turn rather than parking the text.
    (session.deliver(message, true) == Delivery::Queued)
        .then(|| "a turn was already running · your message steers it".to_owned())
}

fn image_parts(images: Vec<crate::clipboard::ClipImage>) -> impl Iterator<Item = (String, String)> {
    images
        .into_iter()
        .map(|image| (image.mime_type, image.data))
}

type Bridge = (
    Receiver<UiEvent>,
    tokio::sync::mpsc::UnboundedSender<Command>,
    std::thread::JoinHandle<()>,
);

/// Every session call happens inside the runtime context; `spawn_run` needs it.
pub(crate) fn spawn_runtime_bridge(
    runtime: tokio::runtime::Runtime,
    session: &Arc<AgentSession>,
    host: &Arc<SubagentHost>,
    ask_rx: Receiver<AskRequest>,
    roster_every: Duration,
) -> Bridge {
    let (ui_tx, ui_rx) = std::sync::mpsc::channel::<UiEvent>();
    let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<Command>();
    let handle = runtime.handle().clone();
    handle.spawn(forward_root(Arc::clone(session), ui_tx.clone()));
    if let Some(rewriter) = session.rewriter() {
        let _ = ui_tx.send(UiEvent::Reply(Reply::Rewriter(rewriter.start())));
    }
    if session.suggester().is_some() {
        let _ = ui_tx.send(UiEvent::Reply(Reply::Suggester));
    }
    if let Some(notice) = yi_types::settings::unset_roles_notice(&session.unset_roles()) {
        let _ = ui_tx.send(UiEvent::Reply(Reply::Notice(notice)));
    }

    let ask_tx = ui_tx.clone();
    std::thread::spawn(move || {
        for ask in ask_rx {
            if ask_tx.send(UiEvent::Ask(ask)).is_err() {
                break;
            }
        }
    });

    let roster_tx = ui_tx.clone();
    let roster_host = Arc::clone(host);
    let roster_handle = handle.clone();
    handle.spawn(async move {
        let mut seen: HashSet<String> = HashSet::new();
        let mut interval = tokio::time::interval(roster_every);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            interval.tick().await;
            let children = roster_host.children_view();
            for child in &children {
                let child_id = child.update.id.as_str().to_owned();
                if !seen.insert(child_id.clone()) {
                    continue;
                }
                roster_handle.spawn(forward(
                    child.session.subscribe(),
                    Some(child_id),
                    roster_tx.clone(),
                ));
            }
            if roster_tx.send(UiEvent::Children(children)).is_err() {
                break;
            }
        }
    });

    let driver_session = Arc::clone(session);
    let driver_host = Arc::clone(host);
    let reply_tx = ui_tx.clone();
    let runtime_thread = std::thread::spawn(move || {
        runtime.block_on(async move {
            while let Some(command) = cmd_rx.recv().await {
                match command {
                    Command::Prompt(text) => {
                        if let Some(notice) = submit(&driver_session, &text) {
                            let _ = reply_tx.send(UiEvent::Reply(Reply::Notice(notice)));
                        }
                    }
                    Command::Steer(text) => driver_session.steer_message(user_input(&text)),
                    Command::PromptImages(text, images) => {
                        let message =
                            AgentMessage::user_input_with_images(&text, image_parts(images));
                        if let Some(notice) = submit_message(&driver_session, message) {
                            let _ = reply_tx.send(UiEvent::Reply(Reply::Notice(notice)));
                        }
                    }
                    Command::SteerImages(text, images) => driver_session.steer_message(
                        AgentMessage::user_input_with_images(&text, image_parts(images)),
                    ),
                    Command::SummarizeBranch(stub) => {
                        let session = Arc::clone(&driver_session);
                        tokio::spawn(
                            async move { yi_runtime::summarize_branch(&session, stub).await },
                        );
                    }
                    Command::Rewrite { ask, length, draft } => {
                        let (session, tx) = (Arc::clone(&driver_session), reply_tx.clone());
                        tokio::spawn(async move {
                            let outcome = session.rewrite_draft(length, &draft).await;
                            let _ = tx.send(UiEvent::Reply(Reply::Rewritten { ask, outcome }));
                        });
                    }
                    Command::Suggest { ask } => {
                        let (session, tx) = (Arc::clone(&driver_session), reply_tx.clone());
                        tokio::spawn(async move {
                            let outcome = session.suggest_prompt().await;
                            let _ = tx.send(UiEvent::Reply(Reply::Suggested { ask, outcome }));
                        });
                    }
                    Command::Slash(line) => {
                        crate::port::slash_off_thread(&driver_session, line, &reply_tx);
                    }
                    Command::Answer {
                        child_id,
                        question,
                        text,
                    } => {
                        let told = driver_host.answer_told(&child_id, &question, &text);
                        let _ = reply_tx.send(UiEvent::Reply(crate::port::Reply::Notice(told)));
                    }
                    Command::StopChild(child_id) => {
                        let _a_gone_child_is_stopped = driver_host.interrupt(&child_id);
                    }
                    Command::ChildHistory(child_id) => {
                        if let Some(child) = crate::port::child_of(&driver_host, &child_id) {
                            let entries = crate::port::branch_in(child.session.store());
                            let _ =
                                reply_tx.send(UiEvent::Reply(crate::port::Reply::ChildHistory {
                                    child_id,
                                    entries,
                                }));
                        }
                    }
                    Command::Abort => driver_session.abort(),
                    Command::Shutdown => {
                        driver_session.abort();
                        let _ended = tokio::time::timeout(SHUTDOWN_GRACE, driver_host.end()).await;
                        break;
                    }
                }
            }
        });
        // Incident: a kernel cell running at quit held a blocking thread, and dropping the
        // runtime waited out the cell (up to its 600 s ceiling) before the process exited.
        runtime.shutdown_timeout(QUIT_GRACE);
    });
    (ui_rx, cmd_tx, runtime_thread)
}

#[cfg(test)]
#[path = "../../../runtime/tests/support/faux_model.rs"]
mod faux_model;

#[cfg(test)]
mod tests {
    use super::*;
    use yi_runtime::{ExecutionMode, ProviderStream, SessionConfig, SubagentHostOptions};
    use yi_types::model::Effort;

    #[test]
    fn solo_start_sends_unset_roles_notice() -> Result<(), Box<dyn std::error::Error>> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        let provider = Arc::new(ProviderStream::new(None));
        let model = faux_model::faux_model(128_000);
        let session = Arc::new(AgentSession::new(
            SessionConfig {
                system_prompt: String::new(),
                model: model.clone(),
                thinking_level: None,
                tool_execution: ExecutionMode::Sequential,
            },
            Arc::clone(&provider),
        ));
        session.set_advisor(Arc::new(yi_runtime::advisor::AdvisorRuntime::new(
            yi_runtime::advisor::AdvisorConfig::default(),
            Arc::new(|_| {}),
            None,
        )));
        session.set_suggester(Some(yi_runtime::suggest::Suggester::new(
            Arc::clone(&provider),
            model.clone(),
        )));
        session.set_rewriter(Some(yi_runtime::rewrite::Rewriter::new(
            Arc::clone(&provider),
            model.clone(),
            (Effort::Medium, Default::default()),
            None,
            (std::env::temp_dir(), std::env::temp_dir()),
        )));
        let host = Arc::new(SubagentHost::new(SubagentHostOptions {
            provider: Arc::clone(&provider),
            depth: 0,
            max_depth: 1,
            max_children: 4,
            parent_session_dir: std::env::temp_dir(),
            cwd: std::env::temp_dir(),
            home: std::env::temp_dir(),
            lane_slots: 1,
            defaults: Arc::new(|| (faux_model::faux_model(128_000), Effort::Medium)),
            factory: Arc::new(|_| Err("unused".to_owned())),
            notice: Arc::new(|_, _| {}),
            events: tokio::sync::broadcast::channel(64).0,
            parent_messages: Arc::new(Vec::new),
            report: Arc::new(|_, _| {}),
            attribute: Arc::new(|_| {}),
            store: Arc::new(|| None),
            plans_dir: std::env::temp_dir(),
            family_live: yi_runtime::fetch::KernelServiceMap::new(),
        }));
        let (_ask_tx, ask_rx) = std::sync::mpsc::channel();
        let (ui_rx, cmd_tx, thread) =
            spawn_runtime_bridge(runtime, &session, &host, ask_rx, Duration::from_secs(60));
        let notices: Vec<String> = ui_rx
            .try_iter()
            .filter_map(|event| match event {
                UiEvent::Reply(Reply::Notice(text)) => Some(text),
                _ => None,
            })
            .collect();
        cmd_tx.send(Command::Shutdown)?;
        thread.join().map_err(|_| "runtime thread panicked")?;
        assert_eq!(
            notices,
            [
                "model roles not set: selector (cut bash output is not narrowed) · set them under Settings > Models"
            ]
        );
        Ok(())
    }
}
