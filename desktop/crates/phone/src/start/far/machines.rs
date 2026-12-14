//! VMs, Assets and Remote desktop on a phone: Desktop's own machines adapter, run here as the Mac
//! runs it, since a machine host is named in the app's settings and never served by the daemon.

use std::sync::mpsc::Receiver;

use yd_core::feed::SourceCmd;
use yd_core::inbox::{Closed, FeedTx};
use yd_sources::machines;

use super::Host;

pub fn vms(_: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    machines::vms(out, cmds)
}

pub fn assets(_: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    machines::assets(out, cmds)
}

/// A machine's screen, drawn to the Remote desktop pane's own screen.
pub fn remote(host: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    let screen = host.screen(out.id());
    let show = move |w, h, rgba| match &screen {
        Some(screen) => screen.push(w, h, rgba).map_err(|why| why.to_string()),
        None => Ok(()),
    };
    machines::remote_screen(out, cmds, &show)
}
