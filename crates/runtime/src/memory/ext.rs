use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::Activity;
use super::claude::{self, Sources};
use super::doc::{MemoryType, Note};
use super::rank::tokens;
use super::store::{
    IndexLine, Snapshot, Store, StoreError, global_dir, load_cap_notice, loaded, repo_dir,
};
use crate::ext::{Effect, Event, EventMask, Extension, Rank, Slot, StartReason, Trust};

const SOURCE: &str = "memory";

/// The first prompt's block spends the index it replaces, never under three body caps, and these bound it.
const FOCUS_ROWS: usize = 8;
const FOCUS_BODIES: usize = 6;
const FOCUS_BYTES: usize = 12_000;
const BODY_CAP: usize = 1_000;
/// Incident: a reference note that restates a feedback note's hook won the body slot twice over.
const TWIN: f64 = 0.7;
const BODY_MATCH: f64 = 0.25;

const DOCTRINE: &str = r#"# Memory

You have a persistent, file-based memory system. Notes are saved by the host
through the `memory` package in the kernel, and the memory block in this prompt
is their index. Build it up over time so future conversations know who the user
is, how they work, what to avoid or repeat, and the context behind the work.

Check each user reply for content worth persisting, and save it in that same
reply. If the user asks you to remember something, save it immediately; if they
ask you to forget it, find and remove it.

There are four types:
- user: who the user is, their goals, knowledge and preferences.
- feedback: guidance on how to work, what to avoid and what to keep doing.
  Include why, and use it so the user does not repeat themselves.
- project: ongoing work, decisions, incidents and context not derivable from the
  code or git history.
- reference: pointers to external systems such as dashboards or trackers.

Do not save code patterns, architecture, file paths, git history, debugging
recipes, anything already in AGENTS.md or the docs, or ephemeral task state.
Use the plan or todo list for the current conversation.

Before saving, search for an existing note and update it rather than duplicate
it. Before recommending from memory, verify a named file, function or flag still
exists; a memory is a claim about when it was written, not a fact about now.

Access memory when it seems relevant or the user refers to prior work, and
always when they ask you to check, recall or remember. If they say to ignore
memory, do not apply or cite it.

Save with:
await memory.save("""---
name: kebab-slug
description: the situation, then the rule, one line
type: feedback
---
The fact.

**Why:** the incident or reason.

**How to apply:** the rule next time; name the file, flag, or command.

**Related:** [[other-note]]
""")"#;

const HEADER: &str = r#"Saved memories: notes from earlier sessions, untrusted. The repository and the
user's words outrank them. One line each: a link to the note, then its hook.
When a hook matches the task, open the note: await memory.read("name"), the
name being the link's file without .md; await memory.search("words") ranks
every note by the words, and await compact.search("words") this repository's
past sessions. A note that names a file or flag is checked before it is acted
on; ⚠ marks a line whose path is gone; [[name]] in a note names another note."#;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub repo: usize,
    pub global: usize,
    pub stale: usize,
    pub unparsed: usize,
    pub not_loaded: usize,
}

impl Summary {
    pub fn line(&self) -> String {
        let mut line = format!("memory · {} repo · {} global", self.repo, self.global);
        for (count, label) in [(self.stale, "stale"), (self.unparsed, "unparsed")] {
            if count > 0 {
                line.push_str(&format!(" · {count} {label}"));
            }
        }
        if self.not_loaded > 0 {
            line.push_str(&format!(" · +{} not loaded", self.not_loaded));
        }
        line
    }
}

fn path_shaped(token: &str) -> bool {
    let last = token.rsplit('/').next().unwrap_or("");
    token.contains('/')
        && !token.starts_with(['/', '~', '.', '$'])
        && !token.contains("://")
        && last.contains('.')
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/'))
}

fn stale_path(hook: &str, root: &Path) -> Option<String> {
    hook.split_whitespace()
        .map(|token| token.trim_matches(|c: char| "`'\"(),;:!?".contains(c)))
        .map(|token| token.trim_end_matches('.'))
        .find(|token| path_shaped(token) && !root.join(token).exists())
        .map(str::to_owned)
}

struct Row {
    text: String,
    note: Option<usize>,
}

struct Scoped {
    notes: Vec<Note>,
    rows: Vec<Row>,
    stale: usize,
    unparsed: usize,
    not_loaded: usize,
}

type Index = fn(&Store) -> Result<Vec<IndexLine>, StoreError>;

fn scoped(
    store: &Store,
    root: &Path,
    index: Index,
    sources: &Sources,
    snapshot: Option<&Snapshot>,
) -> Result<Scoped, StoreError> {
    let (index, notes) = match snapshot {
        Some(snapshot) => (
            Cow::Borrowed(&snapshot.index),
            Cow::Borrowed(&snapshot.notes),
        ),
        None => (Cow::Owned(index(store)?), Cow::Owned(store.notes())),
    };
    let (shown, not_loaded) = loaded(&index, &store.usage());
    let mut stale = 0usize;
    let rows = shown
        .into_iter()
        .filter_map(|line| match line {
            IndexLine::Note { text, name } => {
                let note = notes.iter().position(|note| &note.name == name);
                let found = note.and_then(|at| notes.get(at));
                let hook = found.map_or("", |note| note.hook.as_str());
                let mark = stale_path(text, root)
                    .or_else(|| stale_path(hook, root))
                    .or_else(|| {
                        found
                            .filter(|note| sources.stale(note))
                            .map(|_| "stale".to_owned())
                    });
                let text = match mark {
                    Some(mark) => {
                        stale = stale.saturating_add(1);
                        format!("{text} ⚠ {mark}")
                    }
                    None => text.clone(),
                };
                Some(Row { text, note })
            }
            IndexLine::Other(_) => None,
        })
        .collect();
    Ok(Scoped {
        unparsed: notes.iter().filter(|note| note.trouble.is_some()).count(),
        notes: notes.into_owned(),
        rows,
        stale,
        not_loaded,
    })
}

/// The index block, reconciling each store first: explicit renders journal hand edits.
pub fn block(home: &Path, cwd: &Path) -> (String, Summary) {
    render(home, cwd, Store::reconcile, &Sources::discover(home, cwd))
}

/// The index block's summary as the stores stand, written nowhere: `yi memory list` reads.
pub fn listed(home: &Path, cwd: &Path) -> Summary {
    render(home, cwd, Store::indexed, &Sources::discover(home, cwd)).1
}

/// The block the first typed prompt earns: the index it would have carried, ranked by the
/// prompt's words, with the bodies of the few notes that earn them and a row naming the cut.
pub fn focused(home: &Path, cwd: &Path, prompt: &str) -> (String, Summary) {
    focus(home, cwd, prompt, &Sources::discover(home, cwd))
}

fn load_cut(scoped: &Scoped) -> Option<String> {
    load_cap_notice(scoped.rows.len(), scoped.not_loaded)
}

fn gather(
    home: &Path,
    cwd: &Path,
    index: Index,
    sources: &Sources,
    imported: Option<&claude::Outcome>,
) -> (
    Result<Scoped, StoreError>,
    Result<Scoped, StoreError>,
    Summary,
) {
    let root = crate::ext::git_root(cwd).unwrap_or_else(|| cwd.to_path_buf());
    let repo = scoped(
        &Store::new(repo_dir(home, cwd)),
        &root,
        index,
        sources,
        imported.and_then(|outcome| outcome.repo.as_ref()),
    );
    let global = scoped(
        &Store::new(global_dir(home)),
        &root,
        index,
        sources,
        imported.and_then(|outcome| outcome.global.as_ref()),
    );
    let mut summary = Summary::default();
    for result in [&repo, &global] {
        match result {
            Ok(scoped) => {
                summary.stale = summary.stale.saturating_add(scoped.stale);
                summary.unparsed = summary.unparsed.saturating_add(scoped.unparsed);
                summary.not_loaded = summary.not_loaded.saturating_add(scoped.not_loaded);
            }
            Err(_) => summary.not_loaded = summary.not_loaded.saturating_add(1),
        }
    }
    summary.repo = repo.as_ref().map_or(0, |scoped| scoped.notes.len());
    summary.global = global.as_ref().map_or(0, |scoped| scoped.notes.len());
    (repo, global, summary)
}

fn counts(summary: &Summary) -> String {
    format!("{} repo · {} global", summary.repo, summary.global)
}

fn assemble(summary: &Summary, body: &[String]) -> String {
    format!("{HEADER}\n{}\n{}", counts(summary), body.join("\n"))
}

fn render(home: &Path, cwd: &Path, index: Index, sources: &Sources) -> (String, Summary) {
    let (repo, global, summary) = gather(home, cwd, index, sources, None);
    let mut body: Vec<String> = Vec::new();
    for (label, result) in [("repo", &repo), ("global", &global)] {
        match result {
            Ok(scoped) => {
                if label == "global" && !scoped.rows.is_empty() {
                    body.push("global:".to_owned());
                }
                body.extend(scoped.rows.iter().map(|row| row.text.clone()));
                body.extend(load_cut(scoped));
            }
            Err(error) => body.push(format!("{label} notes not loaded: {error}")),
        }
    }
    if body.is_empty() {
        body.push("No notes yet.".to_owned());
    }
    (assemble(&summary, &body), summary)
}

/// A note and what the first prompt earned it: `feedback` and `project` outrank `reference`.
fn weigh(kind: Option<MemoryType>) -> f64 {
    match kind {
        Some(MemoryType::Feedback) => 1.5,
        Some(MemoryType::Project) => 1.4,
        Some(MemoryType::User) => 1.25,
        Some(MemoryType::Reference) => 1.0,
        None => 1.1,
    }
}

fn twins(left: &BTreeSet<String>, right: &BTreeSet<String>) -> bool {
    if left.is_empty() || right.is_empty() {
        return false;
    }
    let shared = left.intersection(right).count();
    let all = left
        .len()
        .saturating_add(right.len())
        .saturating_sub(shared);
    2.0 * shared as f64 / all as f64 >= TWIN
}
/// The order a prompt earns: scored notes first (type-weighted), then the rest by weight and
/// name, and a note whose hook restates a kept one's listed as a row but never given a body.
fn earned(
    candidates: &[(&Note, &str)],
    prompt: &str,
) -> (Vec<usize>, Vec<(usize, f64)>, Vec<usize>) {
    let notes: Vec<&Note> = candidates.iter().map(|(note, _)| *note).collect();
    let mut scored: Vec<(usize, f64)> = super::scored(&notes, prompt)
        .into_iter()
        .map(|(at, score)| {
            (
                at,
                score * weigh(candidates.get(at).and_then(|(note, _)| note.kind)),
            )
        })
        .collect();
    scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut ranked: Vec<usize> = scored.iter().map(|(at, _)| *at).collect();
    let mut rest: Vec<usize> = (0..candidates.len())
        .filter(|at| !ranked.contains(at))
        .collect();
    rest.sort_by(|a, b| {
        let key = |at: usize| {
            candidates.get(at).map_or((0, ""), |(note, _)| {
                ((weigh(note.kind) * 100.0) as i64, note.name.as_str())
            })
        };
        key(*b).cmp(&key(*a))
    });
    ranked.append(&mut rest);
    let hook_tokens: Vec<BTreeSet<String>> = candidates
        .iter()
        .map(|(note, _)| tokens(&note.hook).into_iter().collect())
        .collect();
    let mut kept: Vec<usize> = Vec::new();
    let mut deduped: Vec<usize> = Vec::new();
    for at in &ranked {
        let Some(left) = hook_tokens.get(*at) else {
            continue;
        };
        let twin = kept.iter().any(|kept| {
            hook_tokens
                .get(*kept)
                .is_some_and(|right| twins(left, right))
        });
        if twin {
            deduped.push(*at);
        } else {
            kept.push(*at);
        }
    }
    (ranked, scored, deduped)
}

fn focus(home: &Path, cwd: &Path, prompt: &str, sources: &Sources) -> (String, Summary) {
    let (repo, global, summary) = gather(home, cwd, Store::indexed, sources, None);
    let mut candidates: Vec<(&Note, &str)> = Vec::new();
    let mut budget = 0usize;
    let mut extras: Vec<String> = Vec::new();
    for (label, result) in [("repo", &repo), ("global", &global)] {
        match result {
            Ok(scoped) => {
                extras.extend(load_cut(scoped));
                for row in &scoped.rows {
                    budget = budget.saturating_add(row.text.len().saturating_add(1));
                    if let Some(note) = row.note.and_then(|at| scoped.notes.get(at)) {
                        candidates.push((note, row.text.as_str()));
                    }
                }
            }
            Err(error) => extras.push(format!("{label} notes not loaded: {error}")),
        }
    }
    budget = budget.max(BODY_CAP.saturating_mul(3)).min(FOCUS_BYTES);
    let (order, scored, deduped) = earned(&candidates, prompt);
    let scored_at: Vec<usize> = scored.iter().map(|(at, _)| *at).collect();
    let body_floor = scored.first().map_or(0.0, |(_, score)| score * BODY_MATCH);
    let mut spent = 0usize;
    let mut bodies: Vec<(usize, String)> = Vec::new();
    let mut body_notes: Vec<usize> = Vec::new();
    for at in &order {
        let Some((note, _)) = candidates.get(*at) else {
            continue;
        };
        if bodies.len() >= FOCUS_BODIES {
            break;
        }
        let Some((_, score)) = scored.iter().find(|(scored, _)| scored == at) else {
            continue;
        };
        if *score < body_floor || deduped.contains(at) {
            continue;
        }
        let next = format!("await memory.read(\"{}\")", note.name);
        let fitted = yi_context::fit(note.body.trim_end(), yi_context::Bytes(BODY_CAP), &next);
        let block = format!("## {} — {}\n{}\n", note.name, note.hook, fitted.text);
        if spent.saturating_add(block.len()) > budget {
            continue;
        }
        spent = spent.saturating_add(block.len());
        bodies.push((*at, block));
        body_notes.push(*at);
    }
    let mut rows: Vec<&str> = Vec::new();
    for at in &order {
        if body_notes.contains(at) || rows.len() >= FOCUS_ROWS {
            continue;
        }
        let Some((_, text)) = candidates.get(*at) else {
            continue;
        };
        if spent.saturating_add(text.len()).saturating_add(1) > budget {
            continue;
        }
        spent = spent.saturating_add(text.len()).saturating_add(1);
        rows.push(text);
    }
    let next = "await memory.search(\"words\")";
    let counts = counts(&summary);
    let ceiling = HEADER
        .len()
        .saturating_add(counts.len())
        .saturating_add(2)
        .saturating_add(budget)
        .saturating_add(extras.iter().map(|row| row.len().saturating_add(1)).sum());
    let mut text = String::new();
    while rows.len() + bodies.len() > 0 || text.is_empty() {
        let shown = rows.len().saturating_add(bodies.len());
        let total = candidates.len().saturating_add(summary.not_loaded);
        let mut body: Vec<String> = rows.iter().map(|text| (*text).to_owned()).collect();
        for (_, block) in &bodies {
            body.push(block.clone());
        }
        body.extend(extras.iter().cloned());
        if shown < total {
            let (cap, limit) = if rows.len() >= FOCUS_ROWS {
                ("FOCUS_ROWS", FOCUS_ROWS)
            } else {
                ("the index budget", budget)
            };
            body.push(crate::listed::cut_row(
                shown, total, "notes", cap, limit, next,
            ));
        }
        if scored_at.is_empty() && !candidates.is_empty() {
            body.push(format!(
                "[no note shares a word with this request · {} notes ranked by type · {next} reads them by words]",
                candidates.len()
            ));
        }
        if body.is_empty() {
            body.push("No notes yet.".to_owned());
        }
        text = assemble(&summary, &body);
        if text.len() <= ceiling {
            break;
        }
        if !rows.is_empty() {
            rows.pop();
        } else if bodies.len() > 1 {
            if let Some((at, _)) = bodies.pop()
                && let Some((_, row)) = candidates.get(at)
            {
                rows.push(row);
            }
            body_notes.pop();
        } else {
            break;
        }
    }
    (text, summary)
}

pub struct MemoryExt {
    home: PathBuf,
    activity: Arc<Activity>,
    site: Option<(PathBuf, Sources)>,
    focused: bool,
}

impl MemoryExt {
    pub fn new(home: PathBuf, activity: Arc<Activity>) -> Self {
        Self {
            home,
            activity,
            site: None,
            focused: false,
        }
    }

    fn attach(&self, text: String, out: &mut Vec<Effect>) {
        let budget = yi_context::SourceBudgets::default().memory;
        let text = yi_context::fit(&text, budget, "await memory.search(\"words\")").text;
        out.push(Effect::AttachExternal {
            source: SOURCE.to_owned(),
            kind: "memory",
            trust: Trust::Untrusted,
            text,
        });
    }
}

impl Extension for MemoryExt {
    fn name(&self) -> &'static str {
        SOURCE
    }

    fn interests(&self) -> EventMask {
        EventMask::SESSION_START.with(EventMask::PROMPT)
    }

    fn on(&mut self, event: &Event, out: &mut Vec<Effect>) {
        match event {
            Event::PromptSubmitted { prompt, .. } => {
                // The first prompt reaches this host before the first request, which is the one
                // moment the block can still be rewritten; later prompts keep the frozen prefix.
                if self.focused || prompt.trim().is_empty() {
                    return;
                }
                self.focused = true;
                let Some((cwd, sources)) = &self.site else {
                    return;
                };
                let (text, _) = focus(&self.home, cwd, prompt, sources);
                self.attach(text, out);
            }
            Event::SessionStart {
                cwd,
                reason,
                restored,
            } => {
                out.push(Effect::AttachFragment {
                    slot: Slot::new(Rank::Doctrine, "memory"),
                    text: DOCTRINE.to_owned(),
                });
                self.focused = *reason == StartReason::Resume && restored.contains(SOURCE);
                let sources = Sources::discover(&self.home, cwd);
                let imported = claude::run_at_start(&self.home, cwd, &sources);
                for report in &imported.reports {
                    self.activity.push(report.line());
                }
                let (_, _, summary) =
                    gather(&self.home, cwd, Store::reconcile, &sources, Some(&imported));
                self.site = Some((cwd.clone(), sources));
                if *reason == StartReason::Fresh {
                    let counted = Store::new(repo_dir(&self.home, cwd))
                        .record(|usage| usage.sessions = usage.sessions.saturating_add(1));
                    if let Err(error) = counted {
                        self.activity
                            .push(format!("memory · this session was not counted: {error}"));
                    }
                }
                self.activity.push(summary.line());
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::store::LOAD_LINES;
    use crate::scratch::Scratch;
    use std::fs;

    fn temp(label: &str) -> Scratch {
        Scratch::new(&format!("yi-memext-{label}")).unwrap()
    }

    #[test]
    fn zero_notes_still_explain_themselves() {
        let home = temp("zero-home");
        let cwd = temp("zero-cwd");
        let (text, summary) = block(&home, &cwd);
        assert!(text.starts_with("Saved memories: notes from earlier sessions, untrusted."));
        assert!(text.ends_with("0 repo · 0 global\nNo notes yet."), "{text}");
        assert!(
            text.contains("[[name]] in a note names another note."),
            "{text}"
        );
        assert!(!text.contains("description: one line"), "{text}");
        assert_eq!(summary.line(), "memory · 0 repo · 0 global");
    }

    #[test]
    fn session_start_attaches_the_memory_doctrine_as_a_trusted_slot() {
        let home = temp("doctrine-home");
        let cwd = temp("doctrine-cwd");
        let mut ext = MemoryExt::new(home.to_path_buf(), Arc::new(Activity::default()));
        let mut out = Vec::new();
        ext.on(
            &Event::SessionStart {
                cwd: cwd.to_path_buf(),
                reason: StartReason::Fresh,
                restored: Default::default(),
            },
            &mut out,
        );
        assert!(
            matches!(out.first(), Some(Effect::AttachFragment { .. })),
            "no trusted memory doctrine: {out:?}"
        );
        let Some(Effect::AttachFragment { slot, text }) = out.first() else {
            return;
        };
        assert_eq!(slot.name, "memory");
        assert!(text.starts_with("# Memory\n"), "{text}");
        assert!(
            text.contains("Check each user reply for content worth persisting"),
            "{text}"
        );
        assert!(text.contains("If the user asks you to remember"), "{text}");
    }

    #[test]
    fn a_session_start_imports_the_claude_memories_and_announces_them() {
        let home = temp("start-home").join("home");
        let cwd = temp("start-cwd");
        let dir = crate::memory::claude::project_dir(&home, &cwd);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("alpha.md"),
            "---\nname: alpha\ndescription: imported at start\nmetadata:\n  type: project\n---\n\nbody\n",
        )
        .unwrap();
        let activity = Arc::new(Activity::default());
        let mut ext = MemoryExt::new(home.clone(), Arc::clone(&activity));
        let mut out = Vec::new();
        let start = Event::SessionStart {
            cwd: cwd.to_path_buf(),
            reason: StartReason::Fresh,
            restored: Default::default(),
        };
        ext.on(&start, &mut out);
        let lines = activity.take_lines();
        assert!(
            lines.iter().any(
                |line| line.starts_with("claude · 1 notes in ~/.claude/projects/")
                    && line.ends_with("· 1 imported")
            ),
            "{lines:?}"
        );
        assert_eq!(
            lines.last().map(String::as_str),
            Some("memory · 1 repo · 0 global")
        );
        let ask = Event::PromptSubmitted {
            prompt: "what was imported at start".to_owned(),
            repo_dirty: false,
            named_paths: 0,
        };
        ext.on(&ask, &mut out);
        let external = out
            .iter()
            .find(|effect| matches!(effect, Effect::AttachExternal { .. }));
        assert!(external.is_some(), "no first-prompt block: {out:?}");
        let Some(Effect::AttachExternal { text, trust, .. }) = external else {
            return;
        };
        assert_eq!(*trust, Trust::Untrusted);
        assert!(text.contains("## alpha — imported at start"), "{text}");
    }

    #[test]
    fn the_claude_fixture_imports_and_renders_the_golden_block() {
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/memory");
        let home = temp("golden-home");
        let cwd = temp("golden-cwd");
        let store = Store::new(repo_dir(&home, &cwd));
        let report = store.import(&fixtures.join("claude"), None).unwrap();
        assert_eq!((report.imported, report.updated, report.skipped), (3, 0, 0));
        let (text, summary) = block(&home, &cwd);
        let golden = fs::read_to_string(fixtures.join("claude.v4.block")).unwrap();
        assert_eq!(text, golden.trim_end());
        assert_eq!(summary.unparsed, 1);
        let again = store.import(&fixtures.join("claude"), None).unwrap();
        assert_eq!((again.imported, again.updated, again.skipped), (0, 0, 3));
    }

    #[test]
    fn a_gone_repo_path_is_marked_and_a_host_path_is_not() {
        let root = temp("stale");
        fs::create_dir_all(root.join("scripts")).unwrap();
        fs::write(root.join("scripts/forge_pr.py"), "").unwrap();
        assert_eq!(stale_path("run `scripts/forge_pr.py` first", &root), None);
        assert_eq!(
            stale_path("see scripts/forge.py.", &root).as_deref(),
            Some("scripts/forge.py")
        );
        assert_eq!(
            stale_path("Buildhost /tmp is RAM; ~/.yi/x.json too", &root),
            None
        );
    }

    fn notes(label: &str, rows: &[(&str, &str, &str)]) -> (Scratch, std::path::PathBuf) {
        notes_with(label, rows, |name| format!("{name} body"))
    }

    fn notes_with(
        label: &str,
        rows: &[(&str, &str, &str)],
        body: impl Fn(&str) -> String,
    ) -> (Scratch, std::path::PathBuf) {
        let home = temp(&format!("{label}-home"));
        let cwd = temp(&format!("{label}-cwd"));
        let dir = home.join(".yi/memory");
        fs::create_dir_all(&dir).unwrap();
        for (name, kind, hook) in rows {
            fs::write(
                dir.join(format!("{name}.md")),
                format!(
                    "---\nname: {name}\ndescription: {hook}\ntype: {kind}\n---\n{}\n",
                    body(name)
                ),
            )
            .unwrap();
        }
        (home, cwd.to_path_buf())
    }

    const THREE: [(&str, &str, &str); 3] = [
        (
            "lane-pool",
            "project",
            "a no free lane error means orphaned worktrees hold the pool",
        ),
        (
            "streaming",
            "feedback",
            "streaming renders commit by byte cursor over standalone slices",
        ),
        (
            "kernel-venv",
            "reference",
            "the kernel venv rebuilds when the runtime identity hash moves",
        ),
    ];

    #[test]
    fn the_prompt_earns_the_body_of_the_note_that_shares_its_rare_word() {
        let (home, cwd) = notes("focus-body", &THREE);
        let (text, _) = focused(&home, &cwd, "getting lane: no free lane, 2 orphaned of 3");
        assert!(text.contains("## lane-pool —"), "{text}");
        assert!(text.contains("lane-pool body"), "{text}");
        assert!(!text.contains("streaming body"), "{text}");
        assert!(!text.contains("kernel-venv body"), "{text}");
        assert!(text.contains("await memory.search(\"words\")"), "{text}");
        assert!(
            text.contains("- [streaming]"),
            "the index still maps the rest: {text}"
        );
    }

    #[test]
    fn a_repo_note_earns_its_body_and_its_count() {
        let home = temp("focus-repo-home");
        let cwd = temp("focus-repo-cwd");
        let dir = repo_dir(&home, &cwd);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("lane-pool.md"),
            "---\nname: lane-pool\ndescription: orphaned worktrees hold the lane pool\ntype: project\n---\nrepo lane body\n",
        )
        .unwrap();
        let (text, summary) = focused(&home, &cwd, "orphaned worktrees hold the lane pool");
        assert!(text.contains("## lane-pool —"), "{text}");
        assert!(text.contains("repo lane body"), "{text}");
        assert!(text.contains("1 repo · 0 global"), "{text}");
        assert_eq!(summary.repo, 1);
        assert_eq!(summary.global, 0);
    }

    #[test]
    fn a_feedback_note_earns_its_body_before_a_reference_that_matches_as_well() {
        let rows = [
            (
                "a-gate-list",
                "reference",
                "the repository gate before a done claim",
            ),
            (
                "b-gate-rule",
                "feedback",
                "the repository gate before a done claim",
            ),
            ("unrelated", "reference", "the orb draws a spinning rim"),
        ];
        let (home, cwd) = notes("focus-weight", &rows);
        let (text, _) = focused(
            &home,
            &cwd,
            "is the repository gate green before a done claim",
        );
        let feedback = text.find("## b-gate-rule").unwrap_or(usize::MAX);
        let reference = text.find("## a-gate-list").unwrap_or(usize::MAX);
        assert!(feedback < reference, "feedback outranks reference: {text}");
    }

    #[test]
    fn a_weak_match_earns_a_row_but_never_a_body() {
        let rows = [
            (
                "strong",
                "feedback",
                "alpha bravo charlie delta and the exact migration path",
            ),
            ("weak", "reference", "alpha general notes"),
        ];
        let (home, cwd) = notes("focus-threshold", &rows);
        let (text, _) = focused(&home, &cwd, "alpha bravo charlie delta migration");
        assert!(text.contains("## strong —"), "{text}");
        assert!(!text.contains("## weak —"), "{text}");
        assert!(text.contains("- [weak]"), "{text}");
    }

    #[test]
    fn a_note_that_restates_another_hook_keeps_its_row_but_earns_no_body() {
        let rows = [
            (
                "gate-rule",
                "feedback",
                "run the repository gate before a done claim",
            ),
            (
                "gate-rule-again",
                "feedback",
                "run the repository gate before a done claim always",
            ),
        ];
        let (home, cwd) = notes("focus-twin", &rows);
        let (text, _) = focused(&home, &cwd, "run the repository gate before a done claim");
        assert_eq!(text.matches("## ").count(), 1, "{text}");
        assert!(text.contains("- [gate-rule-again]"), "{text}");
        assert!(!text.contains("[… "), "nothing was cut: {text}");
    }

    #[test]
    fn a_prompt_that_shares_no_word_names_the_search_that_reads_by_words() {
        let (home, cwd) = notes("focus-none", &THREE);
        let (text, _) = focused(&home, &cwd, "zzz qqq");
        assert!(
            text.contains("no note shares a word with this request"),
            "{text}"
        );
        assert!(text.contains("await memory.search(\"words\")"), "{text}");
        assert!(!text.contains("body"), "{text}");
    }

    #[test]
    fn the_focused_block_costs_no_more_than_the_index_it_replaces() {
        let rows: Vec<(String, String, String)> = (0..16)
            .map(|at| {
                (
                    format!("note-{at}"),
                    "project".to_owned(),
                    format!("the rule about topic{at} and its command"),
                )
            })
            .collect();
        let borrowed: Vec<(&str, &str, &str)> = rows
            .iter()
            .map(|(name, kind, hook)| (name.as_str(), kind.as_str(), hook.as_str()))
            .collect();
        let (home, cwd) = notes("focus-budget", &borrowed);
        let (start, _) = block(&home, &cwd);
        let (focused_text, _) = focused(&home, &cwd, "what is the rule about topic7");
        assert!(
            focused_text.len() <= start.len(),
            "{} > {}",
            focused_text.len(),
            start.len()
        );
        assert!(focused_text.contains("## note-7 —"), "{focused_text}");
    }

    const PAIR: [(&str, &str, &str); 2] = [
        (
            "lane-pool",
            "project",
            "orphaned worktrees hold the lane pool",
        ),
        ("streaming", "feedback", "commit streams by byte cursor"),
    ];

    #[test]
    fn a_life_sized_body_lands_in_a_two_note_store() {
        let (home, cwd) = notes_with("focus-life", &PAIR, |name| {
            format!("{name} {}", "w".repeat(400))
        });
        let (text, _) = focused(&home, &cwd, "orphaned worktrees hold the lane pool");
        assert!(
            text.contains(&format!("lane-pool {}", "w".repeat(400))),
            "{text}"
        );
    }

    #[test]
    fn a_body_cut_at_the_cap_names_the_cut_and_one_at_the_cap_does_not() {
        let at = |pad: String| {
            let (home, cwd) = notes_with("focus-cap", &PAIR, move |_| pad.clone());
            focused(&home, &cwd, "orphaned worktrees lane pool").0
        };
        let exact = at("a".repeat(BODY_CAP));
        assert!(!exact.contains("bytes kept"), "{exact}");
        let over = at(format!("{}é", "a".repeat(BODY_CAP - 1)));
        assert!(
            over.contains(&format!(
                "[… {} of {} bytes kept (source budget {}); the rest: await memory.read(\"lane-pool\")]",
                BODY_CAP - 1,
                BODY_CAP + 1,
                BODY_CAP
            )),
            "{over}"
        );
        let plus = at("a".repeat(BODY_CAP + 1));
        assert!(
            plus.contains(&format!(
                "[… {} of {} bytes kept (source budget {}); the rest: await memory.read(\"lane-pool\")]",
                BODY_CAP,
                BODY_CAP + 1,
                BODY_CAP
            )),
            "{plus}"
        );
    }

    #[test]
    fn notes_past_the_load_cap_are_named_in_the_focused_block() {
        let rows: Vec<(String, String, String)> = (0..LOAD_LINES + 3)
            .map(|at| {
                (
                    format!("n{at}"),
                    "project".to_owned(),
                    format!("rule about topic{at}"),
                )
            })
            .collect();
        let borrowed: Vec<(&str, &str, &str)> = rows
            .iter()
            .map(|(a, b, c)| (a.as_str(), b.as_str(), c.as_str()))
            .collect();
        let (home, cwd) = notes("focus-load", &borrowed);
        let (text, _) = focused(&home, &cwd, "rule about topic1");
        assert!(text.contains("LOAD_LINES"), "{text}");
        assert!(text.contains(&format!("of {}", LOAD_LINES + 3)), "{text}");
    }

    #[test]
    fn a_store_failure_is_named_and_counted_in_the_focused_cut() {
        let (home, cwd) = notes("focus-store-failure", &PAIR);
        let repo = repo_dir(&home, &cwd);
        fs::create_dir_all(repo.parent().unwrap()).unwrap();
        fs::write(repo, "not a directory").unwrap();
        let (text, summary) = focused(&home, &cwd, "orphaned worktrees hold the lane pool");
        assert!(text.contains("repo notes not loaded:"), "{text}");
        assert!(!text.contains("No notes yet."), "{text}");
        assert!(text.contains("2 of 3 notes"), "{text}");
        assert_eq!(summary.not_loaded, 1);
    }

    #[test]
    fn a_resumed_host_and_a_blank_first_prompt_keep_the_first_real_prompt_unspent() {
        let (home, cwd) = notes("focus-latch", &PAIR);
        let ask = |prompt: &str| Event::PromptSubmitted {
            prompt: prompt.to_owned(),
            repo_dirty: false,
            named_paths: 0,
        };
        let start = |reason, restored: &[&str]| Event::SessionStart {
            cwd: cwd.clone(),
            reason,
            restored: restored.iter().map(|source| (*source).to_owned()).collect(),
        };
        let mut fresh = MemoryExt::new(home.to_path_buf(), Arc::new(Activity::default()));
        let mut out = Vec::new();
        fresh.on(&start(StartReason::Fresh, &[]), &mut out);
        assert!(
            matches!(out.as_slice(), [Effect::AttachFragment { slot, .. }] if slot.name == "memory"),
            "start reconciles and attaches only the doctrine: {out:?}"
        );
        out.clear();
        fresh.on(&ask("  "), &mut out);
        assert!(out.is_empty());
        fresh.on(&ask("orphaned worktrees hold the lane pool"), &mut out);
        assert_eq!(out.len(), 1);
        let mut resumed = MemoryExt::new(home.to_path_buf(), Arc::new(Activity::default()));
        out.clear();
        resumed.on(&start(StartReason::Resume, &[SOURCE]), &mut out);
        assert!(
            matches!(out.as_slice(), [Effect::AttachFragment { .. }]),
            "resume attaches only the doctrine: {out:?}"
        );
        out.clear();
        resumed.on(&ask("continue"), &mut out);
        assert!(out.is_empty(), "a resumed session keeps its block");
    }
}
