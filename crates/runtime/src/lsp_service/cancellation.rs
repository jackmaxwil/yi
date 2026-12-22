use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use yi_lsp::model::Event;

#[derive(Clone)]
pub struct LspCancellation {
    epoch: Arc<AtomicU64>,
    wake: SyncSender<Event<()>>,
    peers: Vec<LspCancellation>,
}

impl LspCancellation {
    pub(super) fn new(epoch: Arc<AtomicU64>, wake: SyncSender<Event<()>>) -> Self {
        Self {
            epoch,
            wake,
            peers: Vec::new(),
        }
    }

    pub(super) fn many(peers: Vec<LspCancellation>) -> Self {
        if peers.len() == 1 {
            return peers
                .into_iter()
                .next()
                .unwrap_or_else(|| Self::new(Arc::new(AtomicU64::new(0)), sync_channel(1).0));
        }
        Self {
            epoch: Arc::new(AtomicU64::new(0)),
            wake: sync_channel(1).0,
            peers,
        }
    }

    pub fn cancel(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        let _wake = self.wake.try_send(Event::Cmd(()));
        for peer in &self.peers {
            peer.cancel();
        }
    }
}
