//! Changes pane: the thread's uncommitted diff file by file, comments on lines, revert by hunk.

mod bring;
mod edits;
mod lines;
mod merge;
mod scenes;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

use rune::{Cx, El, GrowthSpec, ScrollSpec, Tx, col, row, spacer, text};
use rune_kit::diff::{FileDiff, LineKind, parse};
use yd_core::address::thing::Thing;
use yd_core::address::uri::Address;
use yd_core::feed::Table;
use yd_core::ids::{FeedId, PaneId, ThreadId, WindowId};
use yd_core::kind::Kind;
use yd_core::pane::PaneKind;
use yd_core::row::{Row, Rows};
use yd_core::tokens::Tokens;
use yd_ui::chrome::tabs::{Tab, Tabs};
use yd_ui::overlay::pick::Finder;
use yd_ui::pane::{PaneCx, PaneDef};
use yd_ui::theme::look::{CODE_LINE, META, NONE, colour, white};
use yd_ui::theme::scale::{code_line, line_hit};
use yd_ui::win::{Hub, Win};

use lines::Draw;
use yd_ui::states::status::{Status, body as state_body};

use super::states::WORDS;

pub const FEED: FeedId = yd_core::feed::CHANGES;

/// One row as its key spells it: a diff line (`<pane key>.row.<path>:<hunk>:<index>.L<n>`), or a
/// file's header (`.row.<path>`).
struct Pressed<'a> {
    path: &'a str,
    /// Whether it is of a commit or of an edit the chat made: a version since written over.
    past: bool,
    /// Its number, its hunk and its place there.
    line: Option<(u32, usize, usize)>,
}

fn row_at(key: &str) -> Option<Pressed<'_>> {
    let (_, row) = key.split_once(".row.")?;
    // An unkeyed part inside a row, `<row>/#n`, is no thing: the row one key up is.
    if row.contains("/#") {
        return None;
    }
    let commit = ["commit:", "tree:"]
        .into_iter()
        .find_map(|section| row.strip_prefix(section))
        .and_then(|row| Some(row.split_once(':')?.1));
    let old = commit.or_else(|| row.strip_prefix("edit:"));
    let (path, past) = (old.unwrap_or(row), old.is_some());
    let line = path.rsplit_once(".L").and_then(|(at, n)| {
        let number = n.parse::<u32>().ok().filter(|n| *n > 0)?;
        let mut parts = at.rsplitn(3, ':');
        let (at, hunk) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        Some((parts.next()?, (number, hunk, at)))
    });
    let (path, line) = line.map_or((path, None), |(path, line)| (path, Some(line)));
    Some(Pressed { path, past, line })
}

/// What a row stands for: a diff line is that line of its file, a header the file.
fn thing_at(hub: &Hub, _: PaneId, key: &str) -> Option<Thing> {
    let row = row_at(key)?;
    let address = match row.line {
        Some((n, ..)) => Address::new(Kind::Lines, row.path)
            .ok()?
            .part(format!("L{n}")),
        None => Address::new(Kind::File, row.path).ok()?,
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
    let changed = files(pane.model().tables.get(FEED)).len();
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

/// A hunk a question is about: its file, its place among the file's hunks, and its lines.
/// Incident: with its place alone, a question moved to the next change as one before it left.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Asked {
    pub path: String,
    pub hunk: usize,
    pub lines: String,
}

impl Asked {
    /// The question about a hunk of `path` as the pane lists it now; none when there is none.
    fn of(hub: &Hub, path: &str, hunk: usize) -> Option<Self> {
        let files = files(hub.model.tables.get(FEED));
        let file = files.iter().find(|file| file.path == path)?;
        let lines = lines::written(file.diff.as_ref()?.hunks.get(hunk)?);
        let path = path.to_owned();
        Some(Self { path, hunk, lines })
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
    /// The hunk whose revert waits for a yes.
    pub confirm: Option<Asked>,
    /// The merge of a Yi checkout into the project, once its button is pressed, and the
    /// thread it was pressed for: another thread's Changes does not show it.
    pub merge: Option<ThreadId>,
    /// The commit whose diff is open under it, by its hash.
    pub commit: Option<String>,
    pub bring: bring::Seen,
}

use yd_core::feed::Commit;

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

/// How many parsed lists are kept: a chat's edits, its open commit and the folder's, twice over.
const KEPT: usize = 6;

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
    let files = files(pane.model().tables.get(FEED));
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

fn view(pane: &PaneCx<'_>, _: &mut Cx<Win>) -> El {
    let key = pane.key(PaneKind::Changes);
    crate::files::pane::copy::under(pane, &key, diffs(pane))
}

fn diffs(pane: &PaneCx<'_>) -> El {
    let key = pane.key(PaneKind::Changes);
    let tokens = pane.tokens();
    let empty = State::default();
    let state = pane.state::<State>().unwrap_or(&empty);
    let table = pane.model().tables.get(FEED);
    let shown = pane.thread().map(|thread| thread.id.clone());
    let shown = shown.filter(|shown| state.merge.as_ref() == Some(shown));
    let made = shown.and_then(|id| pane.model().wire.merges.get(&id));
    let said = made.map(|made| merge::line(tokens, &key, pane.pane, made));
    let said = [said, bring::rows(pane, &key, table, &state.bring)];
    let said: Vec<El> = said.into_iter().flatten().collect();
    let ours = pane.thread().map(edits::edits);
    let (commits, more, made) = commits(table, pane.thread().map_or(0, born));
    let heading = match pane.thread().map(|thread| thread.cwd.as_str()) {
        _ if made => "Commits in this chat".to_owned(),
        Some(cwd) if !cwd.is_empty() => {
            format!("Recent commits in {}", crate::new_chat::view::tilde(cwd))
        }
        _ => "Recent commits".to_owned(),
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
    let base = against(table).unwrap_or_default();
    let base = text(base).font(META).color(colour(tokens.faint));
    let to = lane(table).and(repo(table, "base"));
    let bar = bar
        .child(base.truncate().shrink().min_w(0.0))
        .children(to.map(|to| merge::button_of(tokens, &key, pane.pane, to)));
    col()
        .key(key.clone())
        .w_full()
        .h_full()
        .fill(colour(tokens.pane_tint.alpha(tokens.glass_pane)))
        .child(bar)
        .children(said)
        .child(body(
            pane,
            &key,
            (files, parts),
            (commits, heading, state),
            on,
        ))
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
    let header = format!("{key}.row.{named}");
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
        .on_press(move |win: &mut Win, tx: &mut Tx| {
            change(win, pane, |s| s.file = Some(named.clone()));
            tx.scroll_key_to(header.clone(), 0.0);
        })
}

/// Every file's header, lines and comments on one list of virtual rows, in the sections `parts`
/// counts: the chat's own edits, its commits, then what is uncommitted.
fn body(
    pane: &PaneCx<'_>,
    key: &str,
    (files, parts): (Vec<Rc<File>>, lines::Parts),
    (commits, heading, state): (Vec<Commit>, String, &State),
    on: Option<String>,
) -> El {
    let (tokens, now) = (pane.tokens(), pane.model().now);
    let items = lines::items(&files, state, &parts);
    let mut version = DefaultHasher::new();
    (&items, &state.draft, &state.confirm).hash(&mut version);
    let (ours, fixed) = (parts.ours, parts.fixed());
    let open = state.commit.clone().unwrap_or_default();
    // Incident: other files with as many lines kept the last ones' rows, and no chip found its own.
    for f in 0..files.len() {
        lines::row_of(&files, f, (ours, fixed, &open)).hash(&mut version);
    }
    for commit in &commits {
        commit.sha.hash(&mut version);
    }
    for comment in &state.comments {
        comment.id.hash(&mut version);
    }
    let draw = Rc::new(Draw {
        tokens: tokens.clone(),
        key: key.to_owned(),
        pane: pane.pane,
        files,
        items,
        comments: state.comments.clone(),
        draft: state.draft.clone(),
        fixed,
        ours,
        open,
        on,
        commits,
        heading,
        now,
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
        open: String::new(),
        on: None,
        now: yd_core::ids::Millis(0),
    });
    let mut version = DefaultHasher::new();
    patch.hash(&mut version);
    rows(tokens, key, draw, version.finish())
}

/// The uncommitted hunk that holds the line `at` names, as its file and place, or why that line
/// cannot be put back.
pub(crate) fn hunk_at(
    hub: &Hub,
    window: WindowId,
    at: &Address,
) -> Result<(String, usize), &'static str> {
    const NONE: &str = "Nothing here changed";
    let part = at.part_text().and_then(|part| part.strip_prefix('L'));
    let first = part.and_then(|part| part.split(['-', ':']).next());
    let line: u32 = first.and_then(|n| n.parse().ok()).ok_or(NONE)?;
    let files = files(hub.model.tables.get(FEED));
    let file = files.iter().find(|file| file.path == at.id()).ok_or(NONE)?;
    let hunks = file.diff.as_ref().map_or(&[][..], |diff| &diff.hunks);
    let slug = PaneKind::Changes.slug();
    // Incident: a removed line's old number took the press on the new line of that number, and the
    // wrong change was put back. The pressed row names its hunk; an open file has no such row.
    let row = yd_ui::menu::context::pressed(hub, window);
    let row = row.filter(|key| key.strip_prefix(slug).is_some_and(|k| k.starts_with('-')));
    let row = row.and_then(row_at).filter(|row| row.path == at.id());
    let hunk = match row {
        Some(row) if row.past => return Err("It is of an earlier version"),
        Some(Pressed {
            line: Some((n, hunk, l)),
            ..
        }) if n == line => {
            let found = hunks.get(hunk).and_then(|hunk| hunk.lines.get(l));
            let changed = found.is_some_and(|l| {
                l.kind != LineKind::Context && lines::number(l.kind, l.old, l.new) == Some(n)
            });
            changed.then_some(hunk)
        }
        _ => hunks.iter().position(|hunk| {
            let mut lines = hunk.lines.iter();
            lines.any(|l| l.kind == LineKind::Added && l.new == Some(line))
        }),
    };
    let hunk = hunk.ok_or(NONE)?;
    match file.status.as_str() {
        "A" => Err("A new file has no earlier version"),
        _ => Ok((file.path.clone(), hunk)),
    }
}

/// Asks in the pane in front whether to put `hunk` of `path` back, as its Revert does.
pub(crate) fn offer(win: &mut Win, tx: &mut Tx, path: String, hunk: usize) {
    let pane = crate::acts::front(win);
    let key = format!("{}-{}.ask.{path}:{hunk}", PaneKind::Changes.slug(), pane.0);
    let hub = win.hub.try_borrow().ok();
    let asked = hub.and_then(|hub| Asked::of(&hub, &path, hunk));
    change(win, pane, |state| {
        state.file = Some(path);
        state.confirm = asked;
    });
    tx.scroll_key_to(key, 60.0);
}

/// Brings the changes of the file at `path` to the top of the pane in front: the chat's own edit
/// of it, else the file's in the folder. A path neither lists leaves the pane as it is.
pub(crate) fn of_file(win: &mut Win, tx: &mut Tx, path: &str) {
    let pane = crate::acts::front(win);
    let named = win.hub.try_borrow().ok().and_then(|hub| {
        let thread = yd_ui::shown::thread(&hub, win.window)?;
        let (ours, folder) = (edits::edits(thread), files(hub.model.tables.get(FEED)));
        let path = yd_core::address::in_folder(path, yd_ui::shown::works_in(&hub, thread));
        let on = |file: &Rc<File>| file.path == path;
        let own = ours.iter().position(on);
        own.map(|f| lines::row_of(&ours, f, (ours.len(), 0, "")))
            .or_else(|| folder.iter().any(on).then(|| path.to_owned()))
    });
    if let Some(named) = named {
        let key = format!("{}-{}.row.{named}", PaneKind::Changes.slug(), pane.0);
        change(win, pane, |state| state.file = Some(named));
        tx.scroll_key_to(key, 0.0);
    }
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
