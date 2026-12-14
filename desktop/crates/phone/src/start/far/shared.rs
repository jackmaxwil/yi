//! Desktop's language servers, debugger and plugins as Desktop on the host puts them on its
//! daemon: the newest set when the panel opens, then each set the daemon passes on.

use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::time::Duration;

use serde_json::{Value, json};
use yd_core::feed::{FeedEvent, FeedStatus, SourceCmd};
use yd_core::inbox::{Closed, FeedTx};
use yd_core::row::Row;
use yd_core::wire::request::{AcpFeed, FEED, FEED_GET};

use super::{Host, plain, until};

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
        let cut = "[… 500 of 501 rows (MAX_FEED_ROWS 500); the rest are in Desktop on the host]";
        let first = vec!["rust-analyzer".to_owned(), cut.to_owned()];
        assert_eq!(seen, [first, Vec::new()], "each set the panel showed");
        assert_eq!(
            model.tables.get(LSP).map(|t| t.status().clone()),
            Some(FeedStatus::Live)
        );
        tx.send(SourceCmd::Close)?;
        Ok(())
    }
}
