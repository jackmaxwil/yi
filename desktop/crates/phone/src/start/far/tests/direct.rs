//! The far sources driven alone over a client, with recorded answers and, where a real host's
//! shape is too large to record, answers in the host's own spelling.

use std::error::Error;
use std::path::PathBuf;
use std::sync::mpsc::sync_channel;
use std::time::Instant;

use serde_json::{Value, json};
use yd_core::command::table::Run;
use yd_core::command::tools::changes::MERGE;
use yd_core::feed::{CHANGES, FILES, FeedStatus, SourceCmd};
use yd_core::ids::ThreadId;
use yd_core::inbox::{Inbox, Sender, inbox};
use yd_core::model::Model;
use yd_core::reduce::state::Link as State;
use yd_core::row::Rows;
use yd_core::wire::client::{Client, Config};
use yd_core::wire::request::BranchDiff;

use super::super::diff::{renamed, rows, unquoted};
use super::super::{changes, files, walk};
use super::{
    CHANGES_RECORDED, Check, FILES_RECORDED, Host, PATIENCE, asked, changes_project, find,
    matches_git,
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
    let far = far::Host::new(client.asker(), "studio".to_owned());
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
    let shown = rows(&at, &dto(tree)?);
    matches_git(&shown, &at, &[base.trim()], false)?;
    let repo = shown.first().ok_or("no repo row")?;
    let held = "with uncommitted edits · 1 untracked file not shown";
    assert_eq!(repo.words("commit"), Some(held));
    let older = rows(&at, &dto(committed)?);
    matches_git(&older, &at, &[base.trim(), "HEAD"], true)?;
    let held = "committed changes only · 1 untracked file not shown";
    assert_eq!(
        older.first().and_then(|repo| repo.words("commit")),
        Some(held)
    );
    Ok(())
}

/// A branch-diff answer as the phone reads it off the wire.
fn dto(answer: &Value) -> Result<BranchDiff, serde_json::Error> {
    serde_json::from_value(answer.clone())
}

/// The recorded host's `worktree` answer for the changes project, rebuilt at `name`.
fn recorded_tree(name: &str) -> Result<(std::path::PathBuf, Value), Box<dyn Error>> {
    let at = changes_project(name)?;
    let host = Host::recorded(CHANGES_RECORDED, &at, Some("studio"))?;
    let answer = (host.answers.iter())
        .find(|(call, _)| call["params"]["worktree"] == true)
        .and_then(|(_, answer)| answer.get("result").cloned());
    Ok((at, answer.ok_or("no worktree answer recorded")?))
}

/// Dies when a patch the host cut at its cap goes silent: every file past the cut keeps the letter
/// git gave it, and the bar says the cap and how many files have no patch here.
#[test]
fn a_patch_the_host_cut_keeps_each_letter_and_says_what_it_lost() -> Check {
    let (at, mut tree) = recorded_tree("patch-cut")?;
    let patch = tree["patch"].as_str().unwrap_or_default().to_owned();
    let second = patch
        .match_indices("\ndiff --git ")
        .nth(1)
        .map(|(at, _)| at);
    let kept = patch
        .get(..=second.ok_or("fewer than three blocks")?)
        .unwrap_or_default();
    let total = super::truth(&at, &[tree["base"].as_str().unwrap_or_default()])?.len();
    tree["patch"] = Value::from(format!(
        "{kept}[… 2 of {total} files shown: the review's patch cap is 4194304 bytes; `git diff x` in the lane has the rest]\n"
    ));
    let shown = rows(&at, &dto(&tree)?);
    let lost = total.saturating_sub(2);
    let said = format!("patch cut at 4 MiB; {lost} files have no patch here");
    let commit = shown
        .first()
        .and_then(|repo| repo.words("commit"))
        .unwrap_or_default();
    assert!(commit.contains(&said), "{commit}");
    for (_, new, _, _, letter) in super::truth(&at, &[tree["base"].as_str().unwrap_or_default()])? {
        let row = shown
            .iter()
            .find(|row| row.words("path") == Some(new.as_str()));
        assert_eq!(
            row.and_then(|row| row.words("status")),
            Some(letter.as_str()),
            "{new}"
        );
    }
    Ok(())
}

/// Dies with an untracked count the host cut at its cap shown as if whole.
#[test]
fn an_untracked_count_the_host_cut_is_shown_as_a_floor() -> Check {
    let (at, mut tree) = recorded_tree("floor")?;
    tree["untrackedCut"] = Value::from(true);
    let commit = |tree: &Value| {
        let shown = rows(&at, &dto(tree).ok()?);
        shown
            .first()
            .and_then(|repo| repo.words("commit"))
            .map(str::to_owned)
    };
    tree["untracked"] = Value::from(7);
    let floor = "with uncommitted edits · at least 7 untracked files not shown";
    assert_eq!(commit(&tree).as_deref(), Some(floor));
    tree["untracked"] = Value::from(0);
    let uncounted = "with uncommitted edits · untracked files not counted";
    assert_eq!(commit(&tree).as_deref(), Some(uncounted));
    Ok(())
}

/// Dies with an untracked file the host sends as a new-file patch shown as "not shown", or with
/// its lines missing from the project's counts.
#[test]
fn an_untracked_file_the_host_sends_as_a_patch_is_a_change_row() -> Check {
    let (at, mut tree) = recorded_tree("untracked")?;
    tree["untracked"] = Value::from(1);
    let was: u64 = rows(&at, &dto(&tree)?)
        .first()
        .and_then(|repo| repo.words("added"))
        .ok_or("no added total")?
        .parse()?;
    let patch = "diff --git a/loose.txt b/loose.txt\nnew file mode 100644\nindex 0000000..3e5b3a1\n--- /dev/null\n+++ b/loose.txt\n@@ -0,0 +1,2 @@\n+one\n+two\n";
    tree["untrackedPatch"] = Value::from(patch);
    let shown = rows(&at, &dto(&tree)?);
    let row = shown
        .iter()
        .find(|row| row.words("path") == Some("loose.txt"))
        .ok_or("no untracked row")?;
    assert_eq!(row.words("status"), Some("A"));
    assert_eq!(row.words("added"), Some("2"));
    assert_eq!(row.words("removed"), Some("0"));
    let repo = shown.first().ok_or("no repo row")?;
    assert_eq!(
        repo.words("added").ok_or("no added")?.parse::<u64>()?,
        was.saturating_add(2),
        "the project's added lines"
    );
    let held = "with uncommitted edits · 1 untracked file shown";
    assert_eq!(repo.words("commit"), Some(held));
    Ok(())
}

/// Dies when the phone puts a hunk back on its own, when its merge row is not the host's dry
/// plan, or when merging does not ask the host for one.
#[test]
fn a_hunk_goes_back_and_a_checkout_merges_by_the_hosts_verbs() -> Check {
    let at = changes_project("verbs")?;
    let plan = json!({"branch": "yi/0f3e", "base": "main", "home": "/p", "commits": 2, "files": 3});
    let hunk = "@@ -1 +1 @@".to_owned();
    let host = Host::recorded(CHANGES_RECORDED, &at, Some("studio"))?
        .with(
            "_yi/revert_hunk",
            json!({"path": "src/main.rs", "hunk": hunk}),
            json!({}),
        )
        .with("_yi/merge", json!({"dry": true}), json!({"plan": plan}))
        .with(
            "_yi/merge",
            json!({"dry": false}),
            json!({"plan": plan, "said": "Merged yi/0f3e into main in /p: 3 files."}),
        );
    let mut joined = joined(&host)?;
    let (tx, rx) = sync_channel(8);
    tx.send(SourceCmd::Root(at.clone()))?;
    tx.send(SourceCmd::Revert {
        file: PathBuf::from("src/main.rs"),
        hunk: hunk.clone(),
    })?;
    tx.send(SourceCmd::Run(Run::new(MERGE)))?;
    drop(tx);
    changes(&joined.far, joined.sender.feed(CHANGES), rx)?;
    joined.inbox.drain(&mut joined.model);
    let heard = host.heard();
    let revert = heard
        .iter()
        .find(|call| call["method"] == "_yi/revert_hunk")
        .ok_or("the host's revert was not asked")?;
    assert_eq!(revert["params"]["path"], Value::from("src/main.rs"));
    assert_eq!(revert["params"]["hunk"], Value::from(hunk));
    assert!(
        heard
            .iter()
            .any(|call| call["method"] == "_yi/merge" && call["params"]["dry"] == false),
        "the host's merge was not asked"
    );
    let merge = find(&joined.model, CHANGES, "merge").ok_or("no merge row")?;
    assert_eq!(merge.words("base"), Some("main"));
    assert_eq!(merge.words("branch"), Some("yi/0f3e"));
    assert_eq!(merge.words("done"), Some("1"));
    assert_eq!(
        merge.words("said"),
        Some("Merged yi/0f3e into main in /p: 3 files.")
    );
    Ok(())
}

/// Dies with a merge that would clash offered on the phone as one that can be made, or refused
/// without a word.
#[test]
fn a_merge_that_would_clash_is_refused_in_the_hosts_words() -> Check {
    let at = changes_project("clash")?;
    let plan = json!({"branch": "yi/0f3e", "base": "main", "home": "/p", "commits": 2, "files": 3});
    let why = "main and this chat changed the same lines in 1 file, so nothing was merged.";
    let told = json!({"plan": plan, "refused": why, "clashes": ["src/日本.rs"]});
    let host = Host::recorded(CHANGES_RECORDED, &at, Some("studio"))?
        .with("_yi/merge", json!({"dry": true}), told.clone())
        .with("_yi/merge", json!({"dry": false}), told);
    let mut joined = joined(&host)?;
    let (tx, rx) = sync_channel(8);
    tx.send(SourceCmd::Root(at))?;
    tx.send(SourceCmd::Run(Run::new(MERGE)))?;
    drop(tx);
    changes(&joined.far, joined.sender.feed(CHANGES), rx)?;
    joined.inbox.drain(&mut joined.model);
    let merge = find(&joined.model, CHANGES, "merge").ok_or("no merge row")?;
    assert_eq!(merge.words("base"), Some("main"), "its button shows");
    assert_eq!(merge.words("refused"), Some(why));
    assert_eq!(merge.words("said"), Some(why));
    Ok(())
}

/// Dies with main never offered on a phone, or offered where the host says there is nothing new
/// in it.
#[test]
fn the_phone_says_the_base_moved_only_when_the_host_does() -> Check {
    let offered = json!({"from": "main", "into": "yi/0f3e"});
    let begun = json!({"from": "main", "into": "yi/0f3e", "active": true, "refused": "later"});
    let none = json!({"from": "main", "into": "yi/0f3e", "refused": "nothing new"});
    for (n, (told, moved)) in [(offered, Some("1")), (begun, Some("1")), (none, None)]
        .into_iter()
        .enumerate()
    {
        let at = changes_project(&format!("moved-{n}"))?;
        let host = Host::recorded(CHANGES_RECORDED, &at, Some("studio"))?.with(
            "_yi/bring",
            json!({"do": "look"}),
            told,
        );
        let mut joined = joined(&host)?;
        let (tx, rx) = sync_channel(8);
        tx.send(SourceCmd::Root(at))?;
        drop(tx);
        changes(&joined.far, joined.sender.feed(CHANGES), rx)?;
        joined.inbox.drain(&mut joined.model);
        let repo = find(&joined.model, CHANGES, "repo").ok_or("no repo row")?;
        assert_eq!(repo.words("moved"), moved);
    }
    Ok(())
}

#[test]
fn a_diff_the_host_could_not_make_says_so_and_draws_no_counts() -> Check {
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
    let said = "no comparison: the host found no base commit, or git did not answer in time";
    assert_eq!(table.status(), &FeedStatus::Error(said.to_owned()));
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

/// Dies with the host's model-facing row on a person's screen, or a count it shrank by guessing:
/// each folder's hidden entries are counted whole, in plain words.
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
    let said = "the top folder: 1 hidden by the host's rules, such as a repository's .git; \
                keys: 2 hidden by the host's rules";
    assert_eq!(cut.words("cut"), Some(said));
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

/// Written by `tools/fixtures/far_sources.py WORK far-commits` against `yi serve` on `faux/faux-1`.
const COMMITS_RECORDED: &str = include_str!("../../../../../../fixtures/wire/far-commits.jsonl");

/// Dies with a far Changes that lists no commits, or an opened commit's patch that is not git's:
/// the rows are the host's `_yi/commits` page, and the patch once a commit is opened.
#[test]
fn a_far_hosts_commits_are_its_git_log_and_an_opened_ones_patch() -> Check {
    use yd_core::command::table::Run;
    use yd_core::command::tools::changes::COMMIT_OPEN;
    let at = changes_project("commits")?;
    let host = Host::recorded(COMMITS_RECORDED, &at, Some("studio"))?;
    let mut joined = joined(&host)?;
    let logged = super::git(&at, &["log", "--format=%h %s"])?;
    let listed: Vec<(&str, &str)> = logged.lines().filter_map(|l| l.split_once(' ')).collect();
    let (newest, _) = *listed.first().ok_or("no commit")?;
    let (tx, rx) = sync_channel(4);
    tx.send(SourceCmd::Root(at.clone()))?;
    let mut open = Run::new(COMMIT_OPEN);
    open.text = Some(newest.to_owned());
    tx.send(SourceCmd::Run(open))?;
    drop(tx);
    changes(&joined.far, joined.sender.feed(CHANGES), rx)?;
    joined.inbox.drain(&mut joined.model);
    let table = joined.model.tables.get(CHANGES).ok_or("no changes table")?;
    let rows: Vec<_> = (0..table.len()).filter_map(|i| table.get(i)).collect();
    let mut shown: Vec<(String, String)> = rows
        .iter()
        .filter_map(|row| {
            let sha = row.id.as_str().strip_prefix("commit:")?;
            Some((sha.to_owned(), row.words("subject")?.to_owned()))
        })
        .collect();
    let mut want: Vec<(String, String)> = listed
        .iter()
        .map(|(sha, subject)| ((*sha).to_owned(), (*subject).to_owned()))
        .collect();
    // The recorder's commits share one date, so the order is the pane's to keep, not the feed's.
    shown.sort();
    want.sort();
    assert_eq!(shown, want, "the host's commits");
    let opened = rows
        .iter()
        .find(|row| row.id.as_str() == format!("commit:{newest}"))
        .and_then(|row| row.words("patch"))
        .ok_or("the opened commit has no patch")?;
    let shown_by_git = super::git(&at, &["show", "--no-color", "--format=", newest])?;
    assert_eq!(opened, shown_by_git);
    Ok(())
}
