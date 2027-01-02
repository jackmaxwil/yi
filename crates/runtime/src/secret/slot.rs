use std::sync::{Arc, Mutex};

use super::{REGISTRY, SecretBroker, SecretError};

/// A session's one helper process, started by the first thing that needs it and ended with the
/// session. Incident: every session started one, and ten sessions with no secret held ten.
#[derive(Clone, Default)]
pub struct BrokerSlot(Arc<Mutex<Seat>>);

#[derive(Default)]
enum Seat {
    #[default]
    Unstarted,
    Running(Arc<SecretBroker>),
    Ended,
}

impl BrokerSlot {
    fn seat(&self) -> std::sync::MutexGuard<'_, Seat> {
        (self.0.lock()).unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn set(&self, broker: SecretBroker) {
        *self.seat() = Seat::Running(Arc::new(broker));
    }

    pub(crate) fn start(&self) -> Result<Arc<SecretBroker>, SecretError> {
        let mut seat = self.seat();
        match &*seat {
            Seat::Running(broker) => return Ok(Arc::clone(broker)),
            Seat::Ended => return Err(SecretError::Refused("the session has ended".to_owned())),
            Seat::Unstarted => {}
        }
        let home = yi_tools::plugin::home().ok_or(SecretError::NoHome)?;
        let broker = Arc::new(SecretBroker::spawn(&home)?);
        *seat = Seat::Running(Arc::clone(&broker));
        Ok(broker)
    }

    /// The helper when there is a secret it could hold: one is running, or one was kept on disk.
    pub(crate) fn held(&self) -> Option<Arc<SecretBroker>> {
        if let Seat::Running(broker) = &*self.seat() {
            return Some(Arc::clone(broker));
        }
        let kept = yi_tools::plugin::home()?.join(REGISTRY).exists();
        kept.then(|| self.start().ok()).flatten()
    }

    pub(crate) fn end(&self) {
        let ended = std::mem::replace(&mut *self.seat(), Seat::Ended);
        drop(ended);
    }
}
