use super::Shared;
use yi_types::message::AgentMessage;

pub(super) fn persist_message(shared: &Shared, message: &AgentMessage, terminate: Option<bool>) {
    let store = shared
        .store
        .lock()
        .map(|handle| handle.clone())
        .unwrap_or_default();
    if let Some(store) = store {
        let mut session = yi_session::lock_session(&store);
        let saved = session.append_message_with_terminate("main", message.clone(), terminate);
        if let Err(error) = saved {
            let prompt = matches!(message, AgentMessage::User { .. });
            failed_save(shared, &mut session, &error, prompt);
        }
    }
}

/// Invariant: a failed save of the conversation stops the run and closes the store, so a reopen
/// loads a true prefix of what ran; it is told once, and after it only a refused `prompt` is.
pub(super) fn failed_save(
    shared: &Shared,
    session: &mut yi_session::SessionStore,
    error: &yi_session::SessionError,
    prompt: bool,
) {
    shared.signal.fire();
    let said = match session.refusal() {
        Some(why) if prompt => format!("Yi refused this prompt: {why}."),
        Some(_) => return,
        None => {
            let path = session.file_path().map(|path| path.display().to_string());
            let why = format!(
                "this session could not save an entry at {}; reopen it to continue from what was saved",
                path.unwrap_or_default()
            );
            let said = format!("Yi could not save this session: {error}. The run stopped: {why}.");
            session.refuse(why);
            said
        }
    };
    if let Ok(mut slot) = shared.save_failure.lock() {
        slot.get_or_insert(said);
    }
}
