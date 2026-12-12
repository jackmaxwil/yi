//! The far sources driven alone over a client, with recorded answers and, where a real host's
//! shape is too large to record, answers in the host's own spelling.

use std::error::Error;
use std::sync::mpsc::sync_channel;
use std::time::Instant;

use serde_json::{Value, json};
use yd_core::feed::{CHANGES, FILES, FeedStatus, SourceCmd};
use yd_core::ids::ThreadId;
use yd_core::inbox::{Inbox, Sender, inbox};
use yd_core::model::Model;
use yd_core::reduce::state::Link as State;
use yd_core::row::Rows;
use yd_core::wire::client::{Client, Config};

use super::super::diff::{renamed, rows, unquoted};
use super::super::{NO_HISTORY, changes, files, walk};
use super::{
    CHANGES_RECORDED, Check, FILES_RECORDED, Host, PATIENCE, asked, changes_project, matches_git,
};
use crate::start::far;

/// A client over `host`, up, and a far host aimed at the recorded session.
struct Joined {
    _client: Client,
    far: far::Host,
    session: ThreadId,
    sender: Sender,
    inbox: Inbox,
    model: Model,
}

fn joined(host: &Host) -> Result<Joined, Box<dyn Error>> {
    let (sender, inbox) = inbox(|| {});
    let config = Config {
        link: Box::new(host.clone()),
        poll: None,
        client: "far-test",
    };
    let client = Client::spawn(config, sender.clone(), yd_sources::server::clock())?;
    let session = host.session().ok_or("no session recorded")?;
    let far = far::Host::new(client.asker());
    far.aim(Some(session.clone()));
    let mut joined = Joined {
        _client: client,
        far,
        session,
        sender,
        inbox,
        model: Model::default(),
    };
    let began = Instant::now();
    while !matches!(joined.model.wire.link, State::Up { .. }) {
        joined.inbox.drain(&mut joined.model);
        if began.elapsed() > PATIENCE {
            return Err("the link never came up".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    Ok(joined)
}

/// A listing answer as the host writes one.
fn listed(names: &[String]) -> Value {
    json!({"text": names.join("\n")})
}

fn folder(address: &str) -> Value {
    json!({"address": address})
}

#[test]
fn a_git_name_is_read_back_from_its_quoting_and_rename_spellings() {
    assert_eq!(unquoted("\"na\\303\\257ve.txt\""), "naïve.txt");
    assert_eq!(unquoted("\"a\\tb\\\"c\\\\\""), "a\tb\"c\\");
    assert_eq!(unquoted("plain name.md"), "plain name.md");
    assert_eq!(renamed("src/{a.rs => b.rs}"), "src/b.rs");
    assert_eq!(renamed("{old => new}/x.rs"), "new/x.rs");
    assert_eq!(renamed("src/{ => deep}/x.rs"), "src/deep/x.rs");
    assert_eq!(renamed("a.rs => b.rs"), "b.rs");
    assert_eq!(renamed("\"docs/na\\303\\257ve.txt\""), "docs/naïve.txt");
}

/// Dies with a rename, a pure rename or a C-quoted name shown as `M` under git's spelling with
/// no patch, against `git diff` over the working tree and over the commits alone.
#[test]
fn renames_and_quoted_names_are_what_git_diff_says() -> Check {
    let at = changes_project("renames")?;
    let base = super::git(&at, &["rev-parse", "--short=8", "main"])?;
    let host = Host::recorded(CHANGES_RECORDED, &at, Some("studio"))?;
    let answers: Vec<&Value> = (host.answers.iter())
        .filter(|(call, _)| call["method"] == "_yi/branch_diff")
        .filter_map(|(_, answer)| answer.get("result"))
        .collect();
    let [tree, committed] = answers.as_slice() else {
        return Err("the recording holds two branch diffs".into());
    };
    assert_eq!(
        tree["base"],
        base.trim(),
        "the checkout is not the one recorded"
    );
    let shown = rows(&at, tree);
    matches_git(&shown, &at, &[base.trim()])?;
    let repo = shown.first().ok_or("no repo row")?;
    let held = "with uncommitted edits · 1 untracked file not shown";
    assert_eq!(repo.words("commit"), Some(held));
    let older = rows(&at, committed);
    matches_git(&older, &at, &[base.trim(), "HEAD"])?;
    let held = "committed changes only · 1 untracked file not shown";
    assert_eq!(
        older.first().and_then(|repo| repo.words("commit")),
        Some(held)
    );
    Ok(())
}

#[test]
fn a_folder_with_no_git_history_says_so_and_draws_no_counts() -> Check {
    let at = changes_project("null")?;
    let host = Host::recorded(CHANGES_RECORDED, &at, Some("studio"))?;
    let host = host.with("_yi/branch_diff", json!({"worktree": true}), Value::Null);
    let mut joined = joined(&host)?;
    let (tx, rx) = sync_channel(4);
    tx.send(SourceCmd::Root(at.clone()))?;
    drop(tx);
    changes(&joined.far, joined.sender.feed(CHANGES), rx)?;
    joined.inbox.drain(&mut joined.model);
    let table = joined.model.tables.get(CHANGES).ok_or("no changes table")?;
    assert_eq!(table.status(), &FeedStatus::Error(NO_HISTORY.to_owned()));
    assert_eq!(table.len(), 0);
    Ok(())
}

/// Dies when a walk keeps reading folders after its entry cap: the folders below the cut cost a
/// read each and show nothing.
#[test]
fn a_walk_stops_whole_at_its_entry_cap() -> Check {
    let at = changes_project("cap")?;
    // `a` holds a folder found before the cap trips in `c`: a walk that only left `c` reads it.
    let files = |at: &str| (0..10_000).map(|n| format!("{at}{n}")).collect::<Vec<_>>();
    let host = Host::recorded(CHANGES_RECORDED, &at, Some("studio"))?
        .with(
            "_yi/read",
            folder("local://."),
            listed(&["a/".into(), "b/".into(), "c/".into()]),
        )
        .with("_yi/read", folder("local://a/"), listed(&["d/".into()]))
        .with("_yi/read", folder("local://b/"), listed(&files("b")))
        .with("_yi/read", folder("local://c/"), listed(&files("c")))
        .with("_yi/read", folder("local://a/d/"), listed(&[]));
    let joined = joined(&host)?;
    let rows = walk::walked(&joined.far, &joined.session)?;
    let cut = rows
        .iter()
        .find(|row| row.id.as_str() == "tree")
        .ok_or("no tree row")?;
    let said = cut.words("cut").unwrap_or_default();
    assert!(
        said.starts_with("19996 files shown: the host's folders are read to 20000 entries"),
        "{said}"
    );
    assert_eq!(
        asked(&host.heard(), "local://a/d/", None),
        0,
        "a folder past the cap was read"
    );
    Ok(())
}

/// Dies with the host's model-facing row on a person's screen: a folder's hidden entries are
/// counted in plain words, and the top's one hidden entry, the workspace's `.git`, is not news.
#[test]
fn what_the_host_hid_is_said_in_a_persons_words() -> Check {
    let at = changes_project("hidden")?;
    let hid = |listed: usize, of: usize| {
        format!(
            "[… {listed} of {of} entries listed · {} behind this session's deny_read or the read gate (a key store, the workspace .git, a device); no call lists them this run]",
            of.saturating_sub(listed)
        )
    };
    let host = Host::recorded(CHANGES_RECORDED, &at, Some("studio"))?
        .with(
            "_yi/read",
            folder("local://."),
            listed(&["keys/".into(), "README".into(), hid(2, 3)]),
        )
        .with(
            "_yi/read",
            folder("local://keys/"),
            listed(&["a.pub".into(), hid(1, 3)]),
        );
    let joined = joined(&host)?;
    let rows = walk::walked(&joined.far, &joined.session)?;
    let cut = rows
        .iter()
        .find(|row| row.id.as_str() == "tree")
        .ok_or("no tree row")?;
    assert_eq!(cut.words("cut"), Some("keys: 2 hidden by the host's rules"));
    Ok(())
}

/// Dies when refreshes that queued while the host was busy each walk the tree again.
#[test]
fn refreshes_queued_together_walk_once() -> Check {
    let at = super::files_project("coalesce")?;
    let host = Host::recorded(FILES_RECORDED, &at, Some("studio"))?;
    let mut joined = joined(&host)?;
    let (tx, rx) = sync_channel(8);
    tx.send(SourceCmd::Root(at.clone()))?;
    for _ in 0..3 {
        tx.send(SourceCmd::Refresh)?;
    }
    drop(tx);
    files(&joined.far, joined.sender.feed(FILES), rx)?;
    joined.inbox.drain(&mut joined.model);
    assert_eq!(asked(&host.heard(), "local://.", None), 1);
    assert!(
        joined
            .model
            .tables
            .get(FILES)
            .is_some_and(|table| table.len() > 1)
    );
    Ok(())
}
