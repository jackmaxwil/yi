//! Changes pane: the thread's uncommitted diff file by file, comments on lines, revert by hunk.

mod bring;
mod edits;
pub mod foot;
mod lines;
mod merge;
mod pieces;
pub mod scenes;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeSet, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use rune::{Cx, El, GrowthSpec, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::diff::{FileDiff, parse};
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::feed::{SourceCmd, Table};
use yd_core::ids::{FeedId, PaneId, ThreadId, WindowId};
use yd_core::kind::Kind;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::row::{Row, Rows};
use yd_core::tokens::Tokens;
use yd_ui::chrome::tabs::{Tab, Tabs};
use yd_ui::kit::chip::{Chip, chip};
use yd_ui::kit::segmented::{segmented, segmented_wide};
use yd_ui::overlay::pick::Finder;
use yd_ui::pane::{PaneCx, PaneDef};
use yd_ui::theme::look::{CODE_LINE, LABEL, META, NONE, colour, white};
use yd_ui::theme::scale::{code_line, line_hit};
use yd_ui::win::{Hub, Win, dispatch};

use lines::Draw;
use yd_ui::states::status::{Status, body as state_body};

use super::states::WORDS;

pub const FEED: FeedId = yd_core::feed::CHANGES;

/// What a row stands for: a diff line (`<pane key>.row.<path>:<hunk>:<index>.L<n>`) is that
/// line of its file, a file's header (`.row.<path>`) the file.
fn thing_at(hub: &Hub, _: PaneId, key: &str) -> Option<Thing> {
    let (_, row) = key.split_once(".row.")?;
    // An unkeyed part inside a row, `<row>/#n`, is no thing: the row one key up is.
    if row.contains("/#") {
        return None;
    }
    let commit = ["commit:", "tree:"]
        .into_iter()
        .find_map(|section| row.strip_prefix(section))
        .and_then(|row| Some(row.split_once(':')?.1));
    let row = commit.or_else(|| row.strip_prefix("edit:")).unwrap_or(row);
    let line = row.rsplit_once(".L").and_then(|(at, n)| {
        let number = n.parse::<u32>().ok().filter(|n| *n > 0)?;
        let mut parts = at.rsplitn(3, ':');
        let counted = |part: Option<&str>| part.is_some_and(|part| part.parse::<u32>().is_ok());
        let placed = counted(parts.next()) && counted(parts.next());
        parts.next().filter(|_| placed).map(|path| (path, number))
    });
    let address = match line {
        Some((path, n)) => Address::new(Kind::Lines, path).ok()?.part(format!("L{n}")),
        None => Address::new(Kind::File, row).ok()?,
    };
    Some(Thing::at(&hub.model, address))
}

pub const DEF: PaneDef = PaneDef {
    kind: PaneKind::Changes,
    view,
    scenes: scenes::SCENES,
    commands: &[],
    settings: &[],
    tabs: Some(tab),
    on_tab: None,
    finder: Some(Finder::Keyed(thing_at)),
};

/// The pane's one tab: how many files changed after its name, their sums as its meta.
fn tab(pane: &PaneCx<'_>) -> Tabs {
    let changed = shown(pane).0;
    let tab = Tab {
        count: u32::try_from(changed).ok().filter(|count| *count > 0),
        meta: meta(pane),
        ..Tab::of(PaneKind::Changes)
    };
    Tabs {
        tabs: vec![tab],
        ..Tabs::default()
    }
}

/// A comment being written under a line: the file, the line and the words so far.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Draft {
    pub path: String,
    pub line: u32,
    pub words: String,
    /// A whole hunk's comment: the lines it spans (`L3-L9`) and its diff text.
    pub hunk: Option<(String, String)>,
}

/// The pane's own state; it travels with the pane.
#[derive(Debug, Default)]
pub struct State {
    /// The file whose chip is on, as [`lines::row_of`] names it; the first file when none.
    pub file: Option<String>,
    /// Comments on lines, as rows with `path`, `line`, `author`, `at`, `status`, `finding`,
    /// `body`: there is no store for them yet, so they live with the pane.
    pub comments: Vec<Row>,
    pub draft: Option<Draft>,
    /// The hunk whose revert waits for a yes: its file and number.
    pub confirm: Option<(String, usize)>,
    /// The merge of a Yi checkout into the project, once its button is pressed, and the
    /// thread it was pressed for: another thread's Changes does not show it.
    pub merge: Option<ThreadId>,
    /// The commit whose diff is open under it, by its hash.
    pub commit: Option<String>,
    pub bring: bring::Seen,
    /// Which changes show, once a person or the first uncommitted work picked, and the thread it
    /// was picked for.
    pub scope: Option<(ThreadId, Scope)>,
    /// The uncommitted pieces drawn whole, by file and number.
    pub open: BTreeSet<(String, usize)>,
    /// The uncommitted piece whose put back waits for a yes, by its id: its number may move.
    pub put_back: Option<String>,
    /// The thread whose commit sheet is up over a narrow window, and how its last commit was then
    /// said to have gone.
    pub sheet: Option<(ThreadId, Option<(bool, String)>)>,
    /// The thread whose message the pane's field holds.
    pub writes: Option<ThreadId>,
}

/// Which changes the pane shows, once the host tells what is uncommitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Uncommitted,
    /// What the chat's last turn wrote.
    Turn,
    /// The chat's edits, its commits and what git holds against the base.
    Branch,
}

const SCOPES: [Scope; 3] = [Scope::Uncommitted, Scope::Turn, Scope::Branch];

/// The thread's uncommitted work and the scope picked; none until its host has told of any, as a
/// host too old for it never does.
fn picked<'a>(pane: &PaneCx<'a>) -> Option<(&'a Uncommitted, Scope)> {
    let id = &pane.thread()?.id;
    let commit = pane.model().wire.commits.get(id)?;
    commit.shown.as_ref()?;
    // The host tells of the folder the session works in, never of the project's behind it.
    if yd_ui::shown::in_project(pane.hub, id) {
        return None;
    }
    let state = pane.state::<State>().and_then(|s| s.scope.as_ref());
    let own = state.filter(|(of, _)| of == id).map(|(_, scope)| *scope);
    let first = match commit.leads() {
        true => Scope::Uncommitted,
        false => Scope::Branch,
    };
    Some((commit, own.unwrap_or(first)))
}

/// How many files the scope on show holds, and their sums as [`meta`] says them.
fn shown(pane: &PaneCx<'_>) -> (usize, String) {
    let files = match (picked(pane), pane.thread()) {
        (Some((commit, Scope::Uncommitted)), _) => pieces::files(commit),
        (Some((_, Scope::Turn)), Some(thread)) => edits::turn(thread),
        _ => files(pane.model().tables.get(FEED)),
    };
    (files.len(), summed(&files))
}

use yd_core::feed::Commit;
use yd_core::reduce::commits::Uncommitted;

/// The commits the chat's checkout made since `since` (unix seconds), newest first, and whether
/// more may remain; true last. With none, the folder's recent commits, false last.
pub fn commits(table: Option<&Table>, since: u64) -> (Vec<Commit>, bool, bool) {
    let rows = table
        .into_iter()
        .flat_map(|t| (0..t.len()).filter_map(|i| t.get(i)));
    let (mut listed, mut more) = (Vec::new(), false);
    for row in rows {
        if row.id.as_str() == "commits" {
            more = matches!(row.get("more"), Some(yd_core::row::Value::Flag(true)));
        }
        let Some(sha) = row.id.as_str().strip_prefix("commit:") else {
            continue;
        };
        let number = |field| row.words(field).and_then(|n| n.parse().ok()).unwrap_or(0);
        listed.push(Commit {
            sha: sha.to_owned(),
            subject: row.words("subject").unwrap_or_default().to_owned(),
            at: number("at"),
            files: usize::try_from(number("files")).unwrap_or(0),
            patch: row.words("patch").map(str::to_owned),
            ahead: matches!(row.get("ahead"), Some(yd_core::row::Value::Flag(true))),
        });
    }
    listed.sort_by_key(|commit| std::cmp::Reverse(commit.at));
    // Incident: a checkout at its base listed main's own merges as "Commits in this chat".
    let ours: Vec<Commit> = listed
        .iter()
        .filter(|commit| commit.ahead && commit.at >= since)
        .cloned()
        .collect();
    if ours.is_empty() {
        return (listed, more, false);
    }
    let more = more && !listed.iter().any(|commit| commit.at < since);
    (ours, more, true)
}

/// When the chat began, in unix seconds: its UUIDv7 id's time, else its first message kept.
fn born(thread: &yd_core::reduce::threads::Thread) -> u64 {
    let hex: String = thread.id.as_str().chars().filter(|c| *c != '-').collect();
    let v7 = hex.get(12..13) == Some("7");
    let id = hex.get(..12).filter(|_| v7);
    let ms = id.and_then(|h| u64::from_str_radix(h, 16).ok());
    let first = || thread.transcript.messages.first().map(|m| m.at.0);
    ms.or_else(first).map_or(0, |ms| ms / 1000)
}

/// One changed file: its path, status letter, counts and parsed diff.
#[derive(Debug, Clone)]
pub struct File {
    pub path: String,
    pub status: String,
    pub added: String,
    pub removed: String,
    pub diff: Option<FileDiff>,
    /// The tree a chat's edit landed in, when it is not the chat's own folder.
    pub folder: Option<String>,
}

impl File {
    /// A file of a commit's patch, as git counts it.
    fn of(diff: FileDiff) -> File {
        File {
            path: diff.path().to_owned(),
            status: String::new(),
            added: diff.additions().to_string(),
            removed: diff.deletions().to_string(),
            diff: Some(diff),
            folder: None,
        }
    }
}

/// How many parsed lists are kept: a chat's edits, its last turn's, its open commit, the folder's
/// and the uncommitted, twice over.
const KEPT: usize = 10;

type Files = Rc<[Rc<File>]>;

thread_local! {
    static PARSED: RefCell<VecDeque<(u64, Files)>> = const { RefCell::new(VecDeque::new()) };
}

/// The files `parse` makes, made once for as long as `what` they come from hashes the same.
/// Incident: every redraw parsed every patch again, up to four times, while a chat was streaming.
fn parsed(what: impl Hash, parse: impl FnOnce() -> Vec<File>) -> Files {
    let mut hasher = DefaultHasher::new();
    what.hash(&mut hasher);
    let key = hasher.finish();
    let found = |kept: &VecDeque<(u64, Files)>| {
        let files = kept.iter().find(|(of, _)| *of == key);
        files.map(|(_, files)| Rc::clone(files))
    };
    if let Some(files) = PARSED.with_borrow(found) {
        return files;
    }
    let files: Files = parse().into_iter().map(Rc::new).collect();
    PARSED.with_borrow_mut(|kept| {
        kept.truncate(KEPT - 1);
        kept.push_front((key, Rc::clone(&files)));
    });
    files
}

/// The changed files in the order the feed sent them.
pub fn files(table: Option<&Table>) -> Files {
    parsed(("feed", table.map(Rows::version)), || listed(table))
}

fn listed(table: Option<&Table>) -> Vec<File> {
    let rows = table
        .into_iter()
        .flat_map(|t| (0..t.len()).filter_map(|i| t.get(i)));
    rows.filter_map(|row| {
        let path = row.id.as_str().strip_prefix("change:")?.to_owned();
        let cell = |field| row.words(field).unwrap_or("0").to_owned();
        let diff = row
            .words("patch")
            .and_then(|patch| parse(patch).into_iter().next());
        Some(File {
            path,
            status: cell("status"),
            added: cell("added"),
            removed: cell("removed"),
            diff,
            folder: None,
        })
    })
    .collect()
}

/// "file" or "files", as `n` asks.
pub fn noun(n: u64) -> &'static str {
    if n == 1 { "file" } else { "files" }
}

/// The meta a pane's tab shows: "2 files · +54 −1".
pub fn meta(pane: &PaneCx<'_>) -> String {
    shown(pane).1
}

fn summed(files: &Files) -> String {
    let sum = |pick: fn(&File) -> &str| {
        files
            .iter()
            .filter_map(|f| pick(f).parse::<u64>().ok())
            .sum::<u64>()
    };
    let noun = noun(files.len() as u64);
    format!(
        "{} {noun} · +{} −{}",
        files.len(),
        sum(|f| &f.added),
        sum(|f| &f.removed)
    )
}

/// A bar narrower than this has no room for its controls and says what it compares with.
const CONTROLS_FROM: f32 = 420.0;

/// A cell of the `repo` row that is there and not empty.
fn repo<'a>(table: Option<&'a Table>, cell: &str) -> Option<&'a str> {
    let repo = table?.find(&yd_core::ids::RowId::new("repo"))?;
    repo.words(cell).filter(|word| !word.is_empty())
}

/// "vs main · a1b9f3e": what the changes are measured against, as the git feed's row says;
/// a thread's own checkout is named first, since its edits are not in the project's folder.
fn against(table: Option<&Table>) -> Option<String> {
    let (base, commit) = (repo(table, "base")?, repo(table, "commit")?);
    Some(match lane(table) {
        Some(branch) => format!("checkout {branch} vs {base} · {commit}"),
        None => format!("vs {base} · {commit}"),
    })
}

/// The branch of the checkout Yi gave the thread, `yi/<session id>`, when it works in one.
fn lane(table: Option<&Table>) -> Option<&str> {
    repo(table, "branch").filter(|branch| branch.starts_with("yi/"))
}

fn view(pane: &PaneCx<'_>, cx: &mut Cx<Win>) -> El {
    let key = pane.key(PaneKind::Changes);
    // Invariant: the read is made on every run, whatever the body turns out to be.
    let narrow = cx
        .layout_size(&key)
        .is_some_and(|size| size[0] < CONTROLS_FROM);
    let body = match picked(pane) {
        Some((commit, scope)) => scoped(pane, &key, (commit, scope, narrow)),
        None => diffs(pane, narrow, false),
    };
    let wire = &pane.model().wire;
    let older = pane.thread().and_then(|t| wire.commits.get(&t.id));
    let older = older.is_some_and(|commit| commit.older).then(|| {
        let words = "This computer's Yi is older: update it to pick and commit changes from here.";
        let words = faint(pane.tokens(), words).wrap().min_w(0.0);
        row().w_full().px(8.0).py(4.0).child(words.shrink())
    });
    let body = match older {
        Some(older) => col().w_full().h_full().child(older).child(body),
        None => body,
    };
    crate::files::pane::menu::named(pane, body)
}

/// The pane once the host tells what is uncommitted: the three scopes, and the one picked.
fn scoped(
    pane: &PaneCx<'_>,
    key: &str,
    (commit, scope, narrow): (&Uncommitted, Scope, bool),
) -> El {
    let (tokens, id) = (pane.tokens(), pane.pane);
    let on = SCOPES.iter().position(|of| *of == scope).unwrap_or(0);
    let words = ["Uncommitted", "This turn", "Branch"];
    let picks = move |win: &mut Win, at: usize| {
        let hub = win.hub.try_borrow().ok();
        let of = hub.and_then(|hub| Some(yd_ui::shown::of_pane(&hub, id)?.id.clone()));
        if let (Some(of), Some(scope)) = (of, SCOPES.get(at)) {
            change(win, id, |state| state.scope = Some((of, *scope)));
            // Main may have moved since, which changes nothing that is uncommitted.
            if *scope == Scope::Branch {
                dispatch(win, Msg::Source(FEED, SourceCmd::Refresh));
            }
        }
    };
    let scopes = format!("{key}.scope");
    let scopes = match narrow {
        true => segmented_wide(tokens, &scopes, &words, on, picks),
        false => segmented(tokens, &scopes, &words, on, picks),
    };
    let mode = |key: &str| segmented(tokens, key, &["Unified", "Split"], 0, |_: &mut Win, _| {});
    let bar = row()
        .key(format!("{key}.bar"))
        .w_full()
        .min_h(30.0)
        .px(8.0)
        .py(4.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], colour(white(tokens.lines)))
        .child(scopes)
        .children((!narrow).then(spacer))
        .children((!narrow).then(|| mode(&format!("{key}.mode"))));
    let blank = State::default();
    let state = pane.state::<State>().unwrap_or(&blank);
    let empty = |words: &str| {
        let words = text(words.to_owned()).font(LABEL).color(colour(tokens.dim));
        let held = col().w_full().grow(1.0).min_h(0.0).center().px(16.0);
        held.child(words.wrap().shrink().min_w(0.0))
    };
    let body = match scope {
        Scope::Branch => diffs(pane, narrow, true).grow(1.0).min_h(0.0),
        Scope::Turn => {
            let files = pane.thread().map(edits::turn).unwrap_or_default();
            let items = lines::bare(&files, state);
            match files.is_empty() {
                true => empty("Yi has changed no files in this turn."),
                false => listing(pane, key, items, Shown::of(files.to_vec(), state)),
            }
        }
        Scope::Uncommitted => {
            let (files, ticked) = (pieces::files(commit), pieces::ticked(commit));
            let cut = commit.shown.as_ref().and_then(|shown| shown.cut.clone());
            let items = pieces::items(&files, &ticked, state, (narrow, cut.is_some()));
            match files.is_empty() {
                true => empty("Nothing is uncommitted. Changes show here as they are made."),
                false => {
                    let shown = Shown {
                        ticked,
                        fixed: 0,
                        cut: cut.unwrap_or_default(),
                        narrow,
                        ..Shown::of(files.to_vec(), state)
                    };
                    listing(pane, key, items, shown)
                }
            }
        }
    };
    // Invariant: a pane's foot is a phone's only where the shell can draw the sheet it opens.
    let window = pane.model().grid.window_of(id).unwrap_or(WindowId(0));
    let phone = yd_ui::grid_view::view::narrow::of(pane.hub, window).is_some();
    let foot = (scope == Scope::Uncommitted).then(|| {
        let key = format!("{key}.foot");
        let foot = foot::Foot {
            pane,
            key: &key,
            commit,
        };
        if phone { foot.bar() } else { foot.wide() }
    });
    col()
        .key(key.to_owned())
        .w_full()
        .h_full()
        .fill(colour(tokens.pane_tint.alpha(tokens.glass_pane)))
        .child(bar)
        .children(merging(pane, key, state))
        .child(body)
        .children(foot)
}

/// Under the pane's bar, whichever changes show: how a merge into the project stands, and the
/// base on its way in.
fn merging(pane: &PaneCx<'_>, key: &str, state: &State) -> Vec<El> {
    let shown = pane.thread().map(|thread| thread.id.clone());
    let shown = shown.filter(|shown| state.merge.as_ref() == Some(shown));
    let made = shown.and_then(|id| pane.model().wire.merges.get(&id));
    let made = made.map(|made| merge::line(pane.tokens(), key, pane.pane, made));
    let table = pane.model().tables.get(FEED);
    let base = bring::rows(pane, key, table, &state.bring);
    [made, base].into_iter().flatten().collect()
}

/// The pane's own body before scopes, and the Branch scope's: `scoped` drops the key, the ground
/// and the controls the scopes' own bar has.
fn diffs(pane: &PaneCx<'_>, narrow: bool, scoped: bool) -> El {
    let key = pane.key(PaneKind::Changes);
    let tokens = pane.tokens();
    let empty = State::default();
    let state = pane.state::<State>().unwrap_or(&empty);
    let table = pane.model().tables.get(FEED);
    let said = match scoped {
        true => Vec::new(),
        false => merging(pane, &key, state),
    };
    let ours = pane.thread().map(edits::edits);
    let (commits, more, made) = commits(table, pane.thread().map_or(0, born));
    let heading = match pane.thread().map(|thread| thread.cwd.as_str()) {
        _ if made => "Commits in this chat".to_owned(),
        // By its name alone: the whole path ran past the pane's edge.
        Some(cwd) if !cwd.is_empty() => {
            let name = cwd.trim_end_matches('/').rsplit('/').next();
            format!("Recent commits in {}", name.unwrap_or(cwd))
        }
        _ => "Recent commits".to_owned(),
    };
    // A checkout is read against where it left its base, so its own commits are in there too.
    let rest = match lane(table).and(repo(table, "base")) {
        Some(base) => format!("All changes since {base}"),
        None => "Uncommitted in the working folder".to_owned(),
    };
    let open = state.commit.as_ref();
    let open = open.and_then(|sha| commits.iter().position(|c| &c.sha == sha));
    let patch = open.and_then(|c| commits.get(c)?.patch.as_deref());
    let opened = patch.map(|patch| {
        let files = || parse(patch).into_iter().map(File::of).collect();
        parsed(("commit", patch), files)
    });
    let (ours, opened) = (ours.as_deref(), opened.as_deref());
    let (ours, opened) = (ours.unwrap_or_default(), opened.unwrap_or_default());
    let parts = lines::Parts {
        ours: ours.len(),
        commits: commits.len(),
        open: open.map(|c| (c, opened.len())),
        more,
    };
    let files: Vec<Rc<File>> = [ours, opened, &files(table)].concat();
    if files.is_empty() && commits.is_empty() {
        let status = Status::of_table(table).unwrap_or(Status::Empty);
        let body = state_body(pane, PaneKind::Changes, &status, &WORDS);
        return match said.is_empty() {
            false => col().w_full().h_full().children(said).child(body),
            true => body,
        };
    }
    let sha = state.commit.as_deref().unwrap_or_default();
    let rows = (0..files.len()).map(|f| lines::row_of(&files, f, (parts.ours, parts.fixed(), sha)));
    let rows: Vec<String> = rows.collect();
    // A row that is gone, as a commit's once it is shut, leaves the first one on.
    let on = state.file.as_ref().filter(|on| rows.contains(on));
    let on = on.or(rows.first()).cloned();
    let chips = files.iter().zip(rows).map(|(file, row)| {
        let on = on.as_ref() == Some(&row);
        file_chip(tokens, &key, pane.pane, (file, row), on)
    });
    let bar = row()
        .key(format!("{key}.chips"))
        .w_full()
        .min_h(22.0)
        .px(8.0)
        .gap(5.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], colour(white(tokens.lines)));
    // The chips give way first, so a narrow pane keeps the merge button whole.
    let held = row().key(format!("{key}.files")).gap(5.0).shrink();
    let held = held.min_w(0.0).scroll_x();
    let bar = bar.child(held.children(chips)).child(spacer());
    // The mockup's rule: the narrow bar drops its controls for what the diff is against.
    let bar = if narrow || lane(table).is_some() {
        let base = against(table).unwrap_or_default();
        let base = text(base).font(META).color(colour(tokens.faint));
        bar.child(base.truncate().shrink().min_w(0.0)).children(
            lane(table)
                .and(repo(table, "base"))
                .map(|base| merge::button_of(tokens, &key, pane.pane, base)),
        )
    } else if scoped {
        bar
    } else {
        let mode = format!("{key}.mode");
        bar.child(chip(tokens, Chip::Plain, "This turn", None, true))
            .child(segmented(
                tokens,
                &mode,
                &["Unified", "Split"],
                0,
                |_: &mut Win, _| {},
            ))
    };
    let items = lines::items(&files, state, &parts);
    let shown = Shown {
        fixed: parts.fixed(),
        ours: parts.ours,
        commits,
        heading,
        rest,
        on,
        ..Shown::of(files, state)
    };
    let body = listing(pane, &key, items, shown);
    let held = col().w_full();
    let held = match scoped {
        true => held,
        false => held
            .key(key.clone())
            .h_full()
            .fill(colour(tokens.pane_tint.alpha(tokens.glass_pane))),
    };
    held.child(bar).children(said).child(body)
}

/// A file's chip. A press brings its header to the top of the list.
/// Incident: it went to the path's row, which the chat's own edits and a commit's files lack.
fn file_chip(
    tokens: &Tokens,
    key: &str,
    pane: PaneId,
    (file, named): (&File, String),
    on: bool,
) -> El {
    let (fill, ink) = if on {
        (tokens.selected, tokens.fg)
    } else {
        (NONE, tokens.dim)
    };
    let name = file
        .path
        .rsplit_once('/')
        .map_or(file.path.as_str(), |(_, name)| name);
    let count = |sign: &str, n: &str, ink| {
        (n != "0").then(|| text([sign, n].concat()).font(CODE_LINE).color(colour(ink)))
    };
    row()
        .key(format!("{key}.chip.{named}"))
        .h(line_hit(tokens).max(18.0))
        .px(6.0)
        .gap(4.0)
        .center_y()
        .radius(5.0)
        .fill(colour(fill))
        .border(1.0, colour(white(tokens.lines)))
        .child(text(name).font(CODE_LINE).color(colour(ink)))
        .children(count("+", &file.added, tokens.ok))
        .children(count("−", &file.removed, tokens.bad))
        .on_press(move |win: &mut Win, tx: &mut Tx| look(win, tx, pane, &named))
}

/// Brings the file on `row`, as [`lines::row_of`] names it, to the top of what `pane` lists.
fn look(win: &mut Win, tx: &mut Tx, pane: PaneId, row: &str) {
    change(win, pane, |s| s.file = Some(row.to_owned()));
    let key = format!("{}-{}", PaneKind::Changes.slug(), pane.0);
    tx.scroll_key_to(format!("{key}.row.{row}"), 0.0);
}

/// Brings the file at `path` to the top of this window's Changes: where the folder's files are
/// listed, else among the chat's own edits, which a commit leaves there alone.
pub fn find(win: &mut Win, tx: &mut Tx, path: &str) {
    let Some(pane) = foot::panes(win).first().copied() else {
        return;
    };
    let own = win.hub.try_borrow().ok().and_then(|hub| {
        let here = |files: &Files| files.iter().position(|file| file.path == path);
        if here(&files(hub.model.tables.get(FEED))).is_some() {
            return None;
        }
        let ours = edits::edits(yd_ui::shown::of_pane(&hub, pane)?);
        let at = here(&ours)?;
        Some(lines::row_of(&ours, at, (ours.len(), ours.len(), "")))
    });
    look(win, tx, pane, own.as_deref().unwrap_or(path));
}

/// What a list of files is drawn from beside the pane: a [`Draw`] without what every list shares.
struct Shown<'a> {
    files: Vec<Rc<File>>,
    state: &'a State,
    fixed: usize,
    ours: usize,
    commits: Vec<Commit>,
    heading: String,
    rest: String,
    on: Option<String>,
    ticked: Vec<pieces::Ticked>,
    cut: String,
    narrow: bool,
}

impl Shown<'_> {
    /// Files that are only read, under no heading.
    fn of(files: Vec<Rc<File>>, state: &State) -> Shown<'_> {
        Shown {
            fixed: files.len(),
            ours: 0,
            files,
            state,
            commits: Vec::new(),
            heading: String::new(),
            rest: String::new(),
            on: None,
            ticked: Vec::new(),
            cut: String::new(),
            narrow: false,
        }
    }
}

/// `items` on one list of virtual rows.
fn listing(pane: &PaneCx<'_>, key: &str, items: Vec<lines::Item>, shown: Shown<'_>) -> El {
    let (tokens, now, state) = (pane.tokens(), pane.model().now, shown.state);
    let mut version = DefaultHasher::new();
    (&items, &state.draft, &state.confirm, &state.put_back).hash(&mut version);
    (&shown.ticked, shown.narrow).hash(&mut version);
    (&shown.heading, &shown.rest).hash(&mut version);
    let open = state.commit.clone().unwrap_or_default();
    // Incident: other files with as many lines kept the last ones' rows, and no chip found its own.
    for f in 0..shown.files.len() {
        lines::row_of(&shown.files, f, (shown.ours, shown.fixed, &open)).hash(&mut version);
    }
    for commit in &shown.commits {
        commit.sha.hash(&mut version);
    }
    for comment in &state.comments {
        comment.id.hash(&mut version);
    }
    let draw = Rc::new(Draw {
        tokens: tokens.clone(),
        key: key.to_owned(),
        pane: pane.pane,
        files: shown.files,
        items,
        comments: state.comments.clone(),
        draft: state.draft.clone(),
        fixed: shown.fixed,
        ours: shown.ours,
        open,
        on: shown.on,
        commits: shown.commits,
        heading: shown.heading,
        rest: shown.rest,
        now,
        ticked: shown.ticked,
        cut: shown.cut,
        narrow: shown.narrow,
    });
    rows(tokens, key, draw, version.finish())
}

fn rows(tokens: &Tokens, key: &str, draw: Rc<Draw>, version: u64) -> El {
    let (keyed, built) = (draw.clone(), draw.clone());
    let stack = col()
        .key(format!("{key}.stack"))
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            draw.items.len(),
            code_line(tokens).line_px(),
            move |_: &Win, at| Cow::Owned(keyed.key_at(at)),
            move |_: &Win, at| built.row_at(at),
        )
        .virtual_rows_version(version);
    col()
        .key(format!("{key}.rows"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(stack)
}

/// One patch as this pane draws a file's lines, for a timeline: read only, on virtual rows.
pub(crate) fn patch_rows(tokens: &Tokens, key: &str, pane: PaneId, patch: &str) -> El {
    let files = parsed(("past", patch), || {
        parse(patch).into_iter().map(File::of).collect()
    });
    let mut items = Vec::new();
    for (file, hunks) in files.iter().enumerate() {
        let hunks = hunks.diff.iter().flat_map(|diff| &diff.hunks).enumerate();
        for (hunk, hunk_lines) in hunks {
            items.extend((0..hunk_lines.lines.len()).map(|line| lines::Item::Line {
                file,
                hunk,
                line,
            }));
        }
    }
    let draw = Rc::new(Draw {
        tokens: tokens.clone(),
        key: key.to_owned(),
        pane,
        fixed: files.len(),
        ours: files.len(),
        files: files.to_vec(),
        items,
        comments: Vec::new(),
        draft: None,
        commits: Vec::new(),
        heading: String::new(),
        rest: String::new(),
        open: String::new(),
        on: None,
        now: yd_core::ids::Millis(0),
        ticked: Vec::new(),
        cut: String::new(),
        narrow: false,
    });
    let mut version = DefaultHasher::new();
    patch.hash(&mut version);
    rows(tokens, key, draw, version.finish())
}

/// Changes this pane's state from a handler.
pub(crate) fn change(win: &mut Win, pane: PaneId, edit: impl FnOnce(&mut State)) {
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(state) = hub.panes.get_mut::<State>(Some(pane))
    {
        edit(state);
    }
}

/// Faint 9.5 words.
pub(crate) fn faint(tokens: &Tokens, words: &str) -> El {
    text(words).font(META).color(colour(tokens.faint))
}
