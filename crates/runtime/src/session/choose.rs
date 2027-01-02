//! Choosing a model nobody knows yet: an engine to start or a server to ask, which takes up to an
//! hour, so it happens on a thread of its own.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use yi_types::model::Model;

use super::AgentSession;
use crate::provider::discover::{known_model, select_model};

impl AgentSession {
    /// Switches to `provider/id`. `None`: it is asked for, the session keeps its model until then,
    /// and `told` gets how that ended, unless another model was chosen meanwhile.
    pub fn choose_model(
        self: &Arc<Self>,
        provider: &str,
        id: &str,
        told: impl FnOnce(Result<(), String>) + Send + 'static,
    ) -> Option<Result<(), String>> {
        let session = Arc::downgrade(self);
        let choice = (self.shared.choices.fetch_add(1, Ordering::SeqCst)).saturating_add(1);
        let known = known_model(provider, id).or_else(|| {
            self.shared.asking.fetch_max(choice, Ordering::SeqCst);
            let asked = ask(provider, id, move |asked| {
                let Some(session) = session.upgrade() else {
                    return;
                };
                if session.choosing_still(choice) {
                    told(asked.map(|model| session.set_model(model)));
                    session.answered(choice);
                }
            });
            asked.err().map(|why| {
                self.answered(choice);
                Err(why)
            })
        })?;
        Some(known.map(|model| self.set_model(model)))
    }

    /// Whether the model chosen last is still asked for, which ends with this process.
    pub fn choosing(&self) -> bool {
        self.choosing_still(self.shared.asking.load(Ordering::SeqCst))
    }

    fn answered(&self, choice: u64) {
        let asking = &self.shared.asking;
        let _a_newer_one_is_asked_for =
            asking.compare_exchange(choice, 0, Ordering::SeqCst, Ordering::SeqCst);
    }

    fn choosing_still(&self, choice: u64) -> bool {
        choice != 0 && self.shared.choices.load(Ordering::SeqCst) == choice
    }
}

fn ask(
    provider: &str,
    id: &str,
    then: impl FnOnce(Result<Model, String>) + Send + 'static,
) -> Result<(), String> {
    let (provider, id) = (provider.to_owned(), id.to_owned());
    std::thread::Builder::new()
        .name("yi-choose-model".to_owned())
        .spawn(move || then(select_model(&provider, &id)))
        .map(drop)
        .map_err(|error| format!("no thread to ask for the model on: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dies with a worker kept for up to an hour by a server asked about a model that another
    /// choice has replaced since.
    #[test]
    fn a_model_chosen_meanwhile_ends_the_wait_for_the_one_asked_for() {
        let model = yi_ai::faux::faux_model();
        let config = crate::SessionConfig {
            system_prompt: String::new(),
            model: model.clone(),
            thinking_level: None,
            tool_execution: yi_loop::ExecutionMode::Sequential,
        };
        let session = AgentSession::new(config, Arc::new(crate::ProviderStream::new(None)));
        assert!(!session.choosing(), "nothing was ever asked for");
        session.shared.choices.store(7, Ordering::SeqCst);
        session.shared.asking.store(7, Ordering::SeqCst);
        assert!(session.choosing());
        session.set_model(model);
        assert!(
            !session.choosing(),
            "the replaced choice is still waited for"
        );
    }
}
