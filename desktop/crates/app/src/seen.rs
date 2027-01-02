//! Which feeds someone can see. The sources that read on a timer are told when the first pane of
//! theirs comes in sight and when the last goes; the files, git and logs rest with the windows.

use std::collections::BTreeSet;

use yd_core::feed::{CHANGES, CONTAINERS, DAEMONS, FILES, HOSTS, SourceCmd};
use yd_core::ids::FeedId;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_panes::daemons::pane::labels;
use yd_panes::live_page;
use yd_panes::logs::pane::FEED as LOGS;
use yd_ui::shown::{seen, sees};
use yd_ui::win::{Win, dispatch};

/// The feeds whose sources read on a timer, each with the pane kind that shows it.
const POLLED: &[(FeedId, PaneKind)] = &[
    (CONTAINERS, PaneKind::Containers),
    (DAEMONS, PaneKind::Daemons),
    (HOSTS, PaneKind::Hosts),
];
/// The panes that read the log lines: their own, a container's, and a plugin's.
const LOGGED: [PaneKind; 3] = [PaneKind::Logs, PaneKind::Containers, PaneKind::Script];

/// What the sources were last told, kept in the hub so every window's poll agrees.
#[derive(Debug, Default)]
struct Told {
    seen: BTreeSet<FeedId>,
    /// The feeds another ask starts, which no one can see now.
    resting: BTreeSet<FeedId>,
    labels: Vec<String>,
}

/// Sends the word when it changed: `Seen` to a source, and the launchd labels.
pub fn poll(win: &mut Win) {
    live_page::watch(win);
    let asks = {
        let Ok(mut hub) = win.hub.try_borrow_mut() else {
            return;
        };
        let polled = POLLED.iter().filter(|(_, kind)| sees(&hub, *kind));
        let now: BTreeSet<FeedId> = polled.map(|(feed, _)| *feed).collect();
        let mut windows = hub.model.grid.windows.iter();
        // Every pane may name a file or a branch, the chat and the status bar too.
        let open = windows.any(|window| seen(&hub, window.id));
        let logged = open && LOGGED.into_iter().any(|kind| sees(&hub, kind));
        let rests = [(FILES, open), (CHANGES, open), (LOGS, logged)];
        let labels = labels(&hub.model);
        let Some(told) = hub.panes.get_mut::<Told>(None) else {
            return;
        };
        // Invariant: a source starts on its first ask, so only a change is sent: a source no
        // pane ever showed is never started to be told it is unseen.
        let mut asks = Vec::new();
        if now.contains(&DAEMONS) && told.labels != labels {
            asks.push((DAEMONS, SourceCmd::Labels(labels.clone())));
            told.labels = labels;
        }
        for (feed, _) in POLLED {
            let (was, is) = (told.seen.contains(feed), now.contains(feed));
            if was != is {
                asks.push((*feed, SourceCmd::Seen(is)));
            }
        }
        told.seen = now;
        for (feed, seen) in rests {
            let changed = match seen {
                true => told.resting.remove(&feed),
                false => told.resting.insert(feed),
            };
            if changed {
                asks.push((feed, SourceCmd::Seen(seen)));
            }
        }
        asks
    };
    for (feed, ask) in asks {
        dispatch(win, Msg::Source(feed, ask));
    }
}
