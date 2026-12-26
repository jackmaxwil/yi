//! Desktop's language servers, debugger and plugins as Desktop on the host puts them on its
//! daemon: the newest set when the panel opens, then each set the daemon passes on.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::Duration;

use serde_json::{Value, json};
use yd_core::feed::{FeedEvent, FeedStatus, SourceCmd};
use yd_core::inbox::{Closed, FeedTx};
use yd_core::row::Row;
use yd_core::wire::request::{AcpFeed, FEED, FEED_GET};

use yd_core::pane::PaneKind;
use yd_core::wire::client::Asker;

use super::{Host, SHARED, plain, until};

/// How long a wait for the next set lasts before the panel's asks are looked at again.
const LOOK: Duration = Duration::from_millis(250);

pub fn shared(host: &Host, out: FeedTx, cmds: Receiver<SourceCmd>) -> Result<(), Closed> {
    let name = out.id().source;
    let heard = host.asker.hear(FEED);
    let asked = host.asker.send(FEED_GET, json!({ "feed": name }));
    match asked.and_then(|pending| pending.wait(until())) {
        Ok(answer) => reset(&out, answer)?,
        Err(why) => out.send(FeedEvent::Status(FeedStatus::Error(plain(host, &why))))?,
    }
    loop {
        match cmds.try_recv() {
            Ok(SourceCmd::Close) | Err(TryRecvError::Disconnected) => return Ok(()),
            Ok(_) | Err(TryRecvError::Empty) => {}
        }
        match heard.recv_timeout(LOOK) {
            Ok(note) if note["feed"] == name => reset(&out, note)?,
            Ok(_) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

/// Says each panel of [`SHARED`] the host serves on `found`: one Desktop put before the phone
/// joined, then each one Desktop puts first while it is joined. Ends when the link or app does.
pub fn offered(asker: &Asker, found: &Sender<PaneKind>, wake: &dyn Fn()) {
    let heard = asker.hear(FEED);
    let said = |kind: PaneKind| {
        let sent = found.send(kind).is_ok();
        wake();
        sent
    };
    for (kind, feed) in SHARED {
        let asked = asker.send(FEED_GET, json!({ "feed": feed.source }));
        let set = asked.and_then(|pending| pending.wait(until()));
        if set.is_ok_and(|set| !set.is_null()) && !said(kind) {
            return;
        }
    }
    for note in heard {
        let kind = SHARED.iter().find(|(_, feed)| note["feed"] == feed.source);
        if kind.is_some_and(|(kind, _)| !said(*kind)) {
            return;
        }
    }
}

/// The panel's rows from one set; null, from a host whose Desktop put none, is no rows. A set the
/// daemon cut ends in a row that says so.
fn reset(out: &FeedTx, set: Value) -> Result<(), Closed> {
    let set: AcpFeed = serde_json::from_value(set).unwrap_or_default();
    let mut rows: Vec<Row> = set
        .rows
        .into_iter()
        .filter_map(|row| serde_json::from_value(row).ok())
        .collect();
    rows.extend(set.cut.map(|cut| Row::new("cut").text("name", cut)));
    out.send(FeedEvent::Reset(rows))?;
    out.send(FeedEvent::Status(FeedStatus::Live))
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::sync_channel;

    use yd_core::feed::{FeedStatus, LSP};
    use yd_core::model::Model;
    use yd_core::row::Rows;

    use super::super::page::tests::{peer, until};
    use super::*;

    type Check = Result<(), Box<dyn std::error::Error>>;

    /// Dies with a phone's Language servers that never shows what Desktop on the host runs, hides
    /// the daemon's cut, takes another feed's set for its own, or keeps a set the host replaced.
    #[test]
    fn a_phone_shows_the_hosts_desktop_language_servers_and_their_cut() -> Check {
        let (host, _said, (_client, sender, inbox)) = peer()?;
        let (tx, rx) = sync_channel(4);
        let out = sender.feed(LSP);
        std::thread::spawn(move || shared(&host, out, rx).ok());
        let mut model = Model::default();
        let mut seen: Vec<Vec<String>> = Vec::new();
        until("the newer, empty set replaces the first", || {
            inbox.drain(&mut model);
            let Some(table) = model.tables.get(LSP) else {
                return false;
            };
            let names = (0..table.len())
                .filter_map(|at| table.get(at))
                .map(|row| row.words("name").unwrap_or_default().to_owned());
            let names: Vec<String> = names.collect();
            if seen.last() != Some(&names) {
                seen.push(names);
            }
            seen.len() > 1 && seen.last().is_some_and(Vec::is_empty)
        })?;
        let cut = yi_types::acp_feed::row_cut(501).unwrap_or_default();
        let first = vec!["rust-analyzer".to_owned(), cut.to_owned()];
        assert_eq!(seen, [first, Vec::new()], "each set the panel showed");
        assert_eq!(
            model.tables.get(LSP).map(|t| t.status().clone()),
            Some(FeedStatus::Live)
        );
        tx.send(SourceCmd::Close)?;
        Ok(())
    }

    /// Dies with a phone that greys Language servers or Debugger though Desktop on the host
    /// serves it, or lists one Desktop never put: the panels are the host's to say.
    #[test]
    fn a_phone_lists_only_the_panels_desktop_on_the_host_has_put() -> Check {
        use yd_core::pane::PaneKind::{Debugger, LanguageServers};
        let (host, _said, _client) = peer()?;
        let (found, heard) = std::sync::mpsc::channel();
        let asker = host.asker.clone();
        std::thread::spawn(move || offered(&asker, &found, &|| {}));
        let mut said = Vec::new();
        until("Desktop's later debugger put is heard", || {
            said.extend(heard.try_iter());
            said.contains(&Debugger)
        })?;
        std::thread::sleep(std::time::Duration::from_millis(400));
        said.extend(heard.try_iter());
        // Each put names its panel again; the phone's list keeps one of each.
        assert_eq!(said, [LanguageServers, LanguageServers, Debugger]);
        Ok(())
    }

    /// Dies with a Debugger panel that waits for ever though Desktop serves it: with no run its
    /// set is empty, which is the answer, and nothing but the open panel asks for it.
    #[test]
    fn an_open_debugger_reads_the_empty_set_desktop_put() -> Check {
        use yd_core::feed::DEBUGGER;
        use yd_core::pane::PaneKind::Debugger;
        let mut phone = crate::root::tests::Phone::bare()?;
        let (said, _heard) = std::sync::mpsc::channel();
        let link = Box::new(super::super::page::tests::Peer(said));
        crate::start::connect(&mut phone.runtime.state, link, std::sync::Arc::new(|| {}));
        phone.until("Desktop serves Debugger", |model| {
            let served = model.wire.served.as_ref();
            served.is_some_and(|served| served.contains(&Debugger))
        })?;
        phone.runtime.update(|win, tx| {
            yd_panes::compact::show(win, tx, Debugger);
        });
        phone.until("the panel's set is read", |model| {
            let table = model.tables.get(DEBUGGER);
            table.is_some_and(|table| *table.status() != FeedStatus::Loading)
        })
    }
}
