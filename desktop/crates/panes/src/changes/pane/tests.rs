use std::cell::RefCell;
use std::error::Error;
use std::rc::Rc;

use rune::{Cx, El, Env, Runtime, col};
use yd_core::feed::{FILES, SourceCmd};
use yd_core::ids::WindowId;
use yd_core::msg::Effect;
use yd_core::wire::request::{MergePlan, MergeResult};
use yd_ui::pane::{PaneCx, SCENE_PANE};
use yd_ui::win::{Hub, Win};

use super::FEED;
use super::scenes::sample;
use crate::test_support::{settle, tap};

mod bring;

type Sent = Rc<RefCell<Vec<Effect>>>;

/// The changes pane alone in a window over the scene's sample; effects land in the vector.
fn window() -> Result<(Runtime<Win>, Sent), Box<dyn Error>> {
    let shared = Hub::new(&[], Vec::new());
    let sent = Rc::new(RefCell::new(Vec::new()));
    {
        let mut hub = shared.try_borrow_mut()?;
        sample(&mut hub);
        let into = sent.clone();
        hub.set_sink(move |effect| into.borrow_mut().push(effect));
    }
    let mut rt = Runtime::new(
        Win::new(shared, WindowId(1)),
        alone,
        (660.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    Ok((rt, sent))
}

fn alone(win: &Win, cx: &mut Cx<Win>) -> El {
    match win.hub.try_borrow() {
        Ok(hub) => (super::DEF.view)(
            &PaneCx {
                hub: &hub,
                pane: SCENE_PANE,
                focused: true,
                edits: None,
            },
            cx,
        ),
        Err(_) => col(),
    }
}

/// Keys of the drawn elements, top to bottom.
fn keys(rt: &Runtime<Win>) -> Vec<(String, [f32; 4])> {
    let mut all: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| Some((e.key?, e.rect)))
        .collect();
    all.sort_by(|a, b| a.1[1].total_cmp(&b.1[1]));
    all
}

fn press_text(rt: &mut Runtime<Win>, words: &str) -> Result<(), Box<dyn Error>> {
    let all = rt.elements();
    let hit = all
        .iter()
        .find(|e| !e.exiting && e.text.as_deref() == Some(words))
        .ok_or(format!("no {words}"))?;
    let [x, y, w, h] = hit.rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    Ok(())
}

#[test]
fn a_comment_sits_under_the_line_it_is_about() -> Result<(), Box<dyn Error>> {
    let (rt, _) = window()?;
    let order: Vec<String> = keys(&rt).into_iter().map(|(key, _)| key).collect();
    let at = |end: &str| {
        order.iter().position(|k| {
            k.starts_with("changes-0.row.src/middleware/rate_limit.rs") && k.ends_with(end)
        })
    };
    let comment = order
        .iter()
        .position(|k| k == "changes-0.comment.0")
        .ok_or("no comment")?;
    assert_eq!(at(".L20").map(|l| l < comment), Some(true), "{order:?}");
    assert_eq!(at(".L21").map(|l| l > comment), Some(true), "{order:?}");
    let line = keys(&rt)
        .into_iter()
        .find(|(k, _)| k.ends_with(".L20"))
        .ok_or("no line 20")?;
    assert_eq!(line.1[3], 16.0, "a diff line is 16 tall");
    Ok(())
}

#[test]
fn a_hunk_is_put_back_only_after_the_question_is_answered() -> Result<(), Box<dyn Error>> {
    let (mut rt, sent) = window()?;
    press_text(&mut rt, "Revert")?;
    assert!(
        sent.borrow().is_empty(),
        "a revert went out before it was asked"
    );
    press_text(&mut rt, "Put back")?;
    let sent = sent.borrow();
    let Some(Effect::Source(FEED, SourceCmd::Revert { file, hunk })) = sent.first() else {
        return Err(format!("no revert sent: {sent:?}").into());
    };
    assert_eq!(
        file.to_str(),
        Some("src/routes/upload.rs"),
        "the new file was offered a revert"
    );
    assert!(hunk.lines().any(|l| l.starts_with('+')), "{hunk}");
    Ok(())
}

#[test]
fn pressing_a_changed_files_name_opens_it_in_the_code_viewer() -> Result<(), Box<dyn Error>> {
    let (mut rt, sent) = window()?;
    press_text(&mut rt, "src/routes/upload.rs")?;
    let read = SourceCmd::Read("src/routes/upload.rs".into());
    assert_eq!(*sent.borrow(), [Effect::Source(FILES, read)]);
    Ok(())
}

#[test]
fn a_diff_line_is_found_as_that_line_and_a_header_as_its_file() -> Result<(), Box<dyn Error>> {
    let hub = Hub::new(&[], Vec::new());
    let hub = hub.try_borrow()?;
    let find = |key: &str| super::thing_at(&hub, SCENE_PANE, key).map(|t| t.address.to_string());
    let line = find("changes-3.row.src/middleware/rate_limit.rs:0:5.L18");
    assert_eq!(
        line.as_deref(),
        Some("yi://lines/src/middleware/rate_limit.rs#L18")
    );
    let header = find("changes-3.row.src/middleware/rate_limit.rs");
    assert_eq!(
        header.as_deref(),
        Some("yi://file/src/middleware/rate_limit.rs")
    );
    assert_eq!(find("changes-3.comment.1"), None, "a comment is no row");
    // Incident: a held line of the chat's own edits opened the menu of a file named `edit:…`.
    let edit = find("changes-3.row.edit:src/middleware/rate_limit.rs:1:2.L20");
    assert_eq!(
        edit.as_deref(),
        Some("yi://lines/src/middleware/rate_limit.rs#L20")
    );
    // Incident: a held word inside a line was taken for a file named after the line, `#2` and all.
    let inside = find("changes-3.row.src/middleware/rate_limit.rs:0:5.L18/#2");
    assert_eq!(
        inside, None,
        "a part of a line is found as its line, one key up"
    );
    Ok(())
}

/// The sample's changes as a Yi checkout's, in a thread of a server that is there.
fn checkout(rt: &mut Runtime<Win>) -> Result<(), Box<dyn Error>> {
    use yd_core::feed::FeedEvent;
    use yd_core::msg::{Msg, step};
    let repo = yd_core::row::Row::new("repo")
        .text("branch", "yi/0f3e")
        .text("commit", "a1b9f3e")
        .text("base", "main");
    {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        step(&mut hub.model, Msg::Feed(FEED, FeedEvent::Upsert(repo)));
        if yd_ui::shown::of_pane(&hub, SCENE_PANE).is_none() {
            crate::code_view::edit::scenes::listed(&mut hub);
        }
    }
    rt.invalidate();
    rt.frame(0.0);
    Ok(())
}

fn plan(branch: &str, home: &str) -> MergeResult {
    MergeResult {
        plan: Some(MergePlan {
            branch: branch.to_owned(),
            base: "main".to_owned(),
            home: home.to_owned(),
            commits: 2,
            files: 3,
        }),
        ..MergeResult::default()
    }
}

/// The host's answer to the last ask of the merge.
fn made(rt: &mut Runtime<Win>, stands: MergeResult) -> Result<(), Box<dyn Error>> {
    let mut hub = rt.state.hub.try_borrow_mut()?;
    let merges = &mut hub.model.wire.merges;
    let merge = merges.values_mut().next().ok_or("the host was not asked")?;
    let said = stands.said.clone().or_else(|| stands.refused.clone());
    *merge = yd_core::reduce::drafts::Merge {
        stands: Some(stands),
        said,
        ..Default::default()
    };
    drop(hub);
    rt.invalidate();
    // The line grows to its new words over some frames.
    for _ in 0..60 {
        rt.frame(0.016);
    }
    Ok(())
}

fn said(said: &str) -> MergeResult {
    MergeResult {
        said: Some(said.to_owned()),
        ..MergeResult::default()
    }
}

/// Merge pressed, and the host's word that it can be made.
fn offered(rt: &mut Runtime<Win>, stands: MergeResult) -> Result<(), Box<dyn Error>> {
    click(rt, "Merge into main")?;
    made(rt, stands)
}

/// A press with a frame between each step: a kit button springs, and takes no press otherwise.
fn click(rt: &mut Runtime<Win>, words: &str) -> Result<(), Box<dyn Error>> {
    let all = rt.elements();
    let hit = all
        .iter()
        .find(|e| !e.exiting && e.text.as_deref() == Some(words));
    let [x, y, w, h] = hit.ok_or(format!("no {words}"))?.rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_move(x, y);
    rt.frame(0.016);
    rt.pointer_down(x, y);
    rt.frame(0.016);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    Ok(())
}

fn line_of(rt: &Runtime<Win>) -> String {
    let all = rt.elements();
    let words = all.iter().filter(|e| !e.exiting);
    let words = words.filter(|e| e.path.contains("changes-0.merge-ask"));
    let words: Vec<String> = words.filter_map(|e| e.text.clone()).collect();
    words.join(" ")
}

/// Dies with a merge made before it is asked about, one of the app's own guess and not the
/// host's plan, or one that cannot be stopped as it runs.
#[test]
fn merge_into_main_asks_first_naming_what_it_takes_then_merges() -> Result<(), Box<dyn Error>> {
    let (mut rt, sent) = window()?;
    checkout(&mut rt)?;
    let asks = |sent: &Sent| {
        let mut sent = sent.borrow_mut();
        let asks = sent.drain(..).filter_map(|effect| match effect {
            Effect::Wire(request) if request.line.contains("_yi/merge") => Some(request.line),
            _ => None,
        });
        asks.collect::<Vec<_>>().join(" ")
    };
    click(&mut rt, "Merge into main")?;
    assert_eq!(line_of(&rt), "Looking…");
    let ask = asks(&sent);
    assert!(
        ask.contains(r#""dry":true"#) && !ask.contains("false"),
        "{ask}"
    );
    made(&mut rt, plan("yi/0f3e", "/w/tally"))?;
    assert_eq!(
        line_of(&rt),
        "Merge yi/0f3e into main in /w/tally? 2 commits, 3 files. A local merge: nothing is pushed. Merge Cancel"
    );
    press_text(&mut rt, "Merge")?;
    let ask = asks(&sent);
    assert!(ask.contains(r#""dry":false"#), "{ask}");
    rt.frame(0.016);
    assert_eq!(line_of(&rt), "Merging… Stop");
    press_text(&mut rt, "Stop")?;
    let ask = asks(&sent);
    assert!(ask.contains(r#""stop":true"#), "{ask}");
    let done = "Merged yi/0f3e into main in /w/tally: 3 files.";
    made(&mut rt, said(done))?;
    assert_eq!(line_of(&rt), [done, " OK"].concat());
    Ok(())
}

/// Dies with no word of why, or no way to end a merge that an app or a worker now gone began.
#[test]
fn a_merge_that_cannot_be_made_says_why_and_offers_none() -> Result<(), Box<dyn Error>> {
    let (mut rt, _) = window()?;
    checkout(&mut rt)?;
    let why = "The project folder has 2 uncommitted changes: commit or stash them first.";
    let refused = |why: &str, running| MergeResult {
        refused: Some(why.to_owned()),
        running,
        ..MergeResult::default()
    };
    offered(&mut rt, refused(why, false))?;
    assert_eq!(line_of(&rt), [why, " OK"].concat());
    let why = "A merge is already running in the project folder.";
    made(&mut rt, refused(why, true))?;
    assert_eq!(line_of(&rt), [why, " Stop OK"].concat());
    Ok(())
}

/// Dogfood: in a 240 point Changes pane the checkout's long name pushed the button out.
#[test]
fn the_merge_button_stays_inside_a_narrow_pane() -> Result<(), Box<dyn Error>> {
    let (mut rt, _) = window()?;
    rt.set_viewport((240.0, 900.0), 1.0);
    let repo = yd_core::row::Row::new("repo")
        .text("branch", "yi/01a1e3bf-507f-7a00-88ba-665daf1488d2")
        .text("commit", "c015abe")
        .text("base", "main");
    {
        use yd_core::msg::{Msg, step};
        let mut hub = rt.state.hub.try_borrow_mut()?;
        let event = yd_core::feed::FeedEvent::Upsert(repo);
        step(&mut hub.model, Msg::Feed(FEED, event));
    }
    checkout(&mut rt)?;
    rt.frame(0.016);
    let all = rt.elements();
    let button = all
        .iter()
        .find(|e| e.key.as_deref() == Some("changes-0.merge"));
    let [x, _, w, _] = button.ok_or("no merge button")?.rect;
    assert!(x >= 0.0 && x + w <= 240.0, "the button is cut: {x} + {w}");
    Ok(())
}

fn typing(rt: &mut Runtime<Win>, key: rune::Key) {
    rt.key(rune::KeyEvent {
        key,
        mods: rune::Mods::default(),
    });
    rt.frame(0.016);
}

/// Plan default 17: a hunk is commented as a whole, and the note rides with its lines.
#[test]
fn comment_on_a_hunk_puts_its_lines_and_a_note_in_the_tray() -> Result<(), Box<dyn Error>> {
    let (mut rt, _) = window()?;
    press_text(&mut rt, "Comment")?;
    rt.frame(0.016);
    typing(&mut rt, rune::Key::Text("Why 20?".into()));
    typing(&mut rt, rune::Key::Enter);
    let hub = rt.state.hub.try_borrow()?;
    let [thing] = hub.model.attached.things.as_slice() else {
        return Err(format!("attached: {:?}", hub.model.attached.things).into());
    };
    assert_eq!(
        thing.address.to_string(),
        "yi://lines/src/middleware/rate_limit.rs#L1-L23"
    );
    let excerpt = thing.excerpt.as_deref().unwrap_or_default();
    assert!(
        excerpt.contains("Why 20?") && excerpt.contains("+const LIMIT: u32 = 20;"),
        "{excerpt}"
    );
    // Dogfood: the agent said the comment "never reached me, only the code did".
    let sent = yd_core::address::attach::blocks(&hub.model.attached.things);
    let said: String = sent.iter().filter_map(|b| b["text"].as_str()).collect();
    let mine = "My review comment on rate_limit.rs lines 1-23: \"Why 20?\"";
    assert!(said.contains(mine), "{said}");
    Ok(())
}

/// The pane's minimum width: what a person reads or presses is whole and on top of nothing.
const NARROW: f32 = 160.0;

fn rect_of(rt: &Runtime<Win>, words: &str) -> Result<[f32; 4], Box<dyn Error>> {
    let all = rt.elements();
    let hit = all
        .iter()
        .find(|e| !e.exiting && e.text.as_deref() == Some(words));
    Ok(hit.ok_or(format!("no {words}"))?.rect)
}

fn apart(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] + a[2] <= b[0] + 0.5
        || b[0] + b[2] <= a[0] + 0.5
        || a[1] + a[3] <= b[1] + 0.5
        || b[1] + b[3] <= a[1] + 0.5
}

/// Every drawn text of a diff line, by its rect.
fn code_texts(rt: &Runtime<Win>) -> Vec<(String, [f32; 4])> {
    let all = rt.elements();
    let lines = all.iter().filter(|e| {
        !e.exiting && e.path.contains("changes-0.row.") && e.path.contains(".L") && e.text.is_some()
    });
    lines
        .filter_map(|e| Some((e.text.clone()?, e.rect)))
        .filter(|(text, _)| !["Revert", "Comment", "Put back", "Keep"].contains(&text.as_str()))
        .collect()
}

#[test]
fn a_narrow_changes_pane_wraps_its_lines_and_cuts_no_control() -> Result<(), Box<dyn Error>> {
    let (mut rt, _) = window()?;
    rt.set_viewport((NARROW, 3000.0), 1.0);
    rt.frame(0.016);
    for (text, rect) in code_texts(&rt) {
        assert!(
            rect[0] + rect[2] <= NARROW + 0.5,
            "{text:?} runs out: {rect:?}"
        );
        let whole = rune::text::advance(&text, yd_ui::theme::look::CODE_LINE) <= rect[2] + 0.5;
        assert!(
            whole || rect[3] > 16.5,
            "{text:?} is cut, not wrapped: {rect:?}"
        );
        // Dogfood: beside Comment and Revert a hunk's first line wrapped a letter a line.
        assert!(whole || rect[2] >= 60.0, "{text:?} is squeezed: {rect:?}");
    }
    for words in ["Revert", "Comment"] {
        let control = rect_of(&rt, words)?;
        assert!(control[0] + control[2] <= NARROW + 0.5, "{words} is cut");
        for (text, rect) in code_texts(&rt) {
            assert!(apart(control, rect), "{words} lies over {text:?}");
        }
    }
    press_text(&mut rt, "Revert")?;
    for _ in 0..3 {
        rt.frame(0.016);
    }
    let asked = rect_of(&rt, "Put these lines back as they were?")?;
    for words in ["Put back", "Keep"] {
        let control = rect_of(&rt, words)?;
        assert!(control[0] + control[2] <= NARROW + 0.5, "{words} is cut");
        assert!(apart(control, asked), "{words} lies over the question");
    }
    // The dogfood round's names: a session id for a branch and a deep project folder.
    let long = plan(
        "yi/01a1e3bf-507f-7a00-88ba-665daf1488d2",
        "/Users/you/Development/dogfood/inst/r2a/projects/tally",
    );
    checkout(&mut rt)?;
    offered(&mut rt, long)?;
    let all = rt.elements();
    let asked = all.iter().find(|e| {
        !e.exiting
            && e.text
                .as_deref()
                .is_some_and(|t| t.starts_with("Merge yi/01a1"))
    });
    let asked = asked.ok_or("no merge question")?.rect;
    assert!(
        asked[0] + asked[2] <= NARROW + 0.5,
        "the question runs out: {asked:?}"
    );
    for words in ["Merge", "Cancel"] {
        let control = rect_of(&rt, words)?;
        assert!(control[0] + control[2] <= NARROW + 0.5, "{words} is cut");
        assert!(
            apart(control, asked),
            "{words} lies over the question: {asked:?}"
        );
    }
    Ok(())
}

/// Dogfood: "Merged … OK" was still shown in another thread's Changes after a switch.
#[test]
fn a_merges_result_shows_only_in_its_own_threads_changes() -> Result<(), Box<dyn Error>> {
    let (mut rt, _) = window()?;
    let (one, two) = (
        include_str!("../../../../../fixtures/wire/approval-allow.jsonl"),
        include_str!("../../../../../fixtures/wire/approval-reject.jsonl"),
    );
    {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        let _ = yd_core::wire::replay::play(&mut hub.model, one);
        let first = yd_core::ids::ThreadId::new("01a1de97-c166-7d2e-9ca8-5dee496589e1");
        yd_ui::shown::pick(&mut hub, WindowId(0), first);
    }
    checkout(&mut rt)?;
    let done = "Merged yi/0f3e into main in /w/tally: 3 files.";
    offered(&mut rt, said(done))?;
    assert_eq!(line_of(&rt), [done, " OK"].concat());
    let other = yd_core::ids::ThreadId::new("01a1de97-c223-744c-8afa-018c5c9ad664");
    {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        let _ = yd_core::wire::replay::play(&mut hub.model, two);
        yd_ui::shown::pick(&mut hub, WindowId(0), other);
    }
    rt.invalidate();
    rt.frame(0.016);
    assert_eq!(line_of(&rt), "", "the other thread shows this merge");
    Ok(())
}

/// The words of the merge line, and their box.
fn merge_words(rt: &Runtime<Win>) -> Result<(String, [f32; 4]), Box<dyn Error>> {
    let all = rt.elements();
    let words = all.iter().find(|e| {
        let text = e.text.as_deref().unwrap_or_default();
        !e.exiting && e.path.contains("changes-0.merge-ask") && text.starts_with("Merge")
    });
    let words = words.ok_or("no merge line")?;
    Ok((words.text.clone().unwrap_or_default(), words.rect))
}

/// Dogfood: a project path with no break in it ran out of its box, under "Merge" and "OK".
#[test]
fn a_long_project_path_in_the_merge_line_stays_inside_its_box() -> Result<(), Box<dyn Error>> {
    let (mut rt, _) = window()?;
    rt.set_viewport((NARROW, 3000.0), 1.0);
    let home = "~/Development/yi-desktop-wt/dogfood/inst/r3/projects/invoices";
    checkout(&mut rt)?;
    offered(&mut rt, plan("yi/0f3e", home))?;
    for step in 0..2 {
        if step == 1 {
            let done = format!("Merged yi/0f3e into main in {home}: 2 files.");
            made(&mut rt, said(&done))?;
        }
        let (words, [_, _, w, h]) = merge_words(&rt)?;
        let options = rune::text::RichLayoutOptions::new().wrap_anywhere();
        let need =
            rune::text::measure_with(&words, &[], yd_ui::theme::look::META, Some(w), options);
        assert!(
            h + 0.5 >= need.1,
            "{words:?} needs {need:?} and has {w} by {h}"
        );
    }
    Ok(())
}

/// Dogfood: "Please also add a test for 0 percent dis" was cut at the narrow pane's edge.
#[test]
fn a_comment_and_its_draft_wrap_inside_a_narrow_pane() -> Result<(), Box<dyn Error>> {
    let (mut rt, _) = window()?;
    rt.set_viewport((NARROW, 3000.0), 1.0);
    let said = "Please also add a test for 0 percent discount";
    press_text(&mut rt, "Comment")?;
    rt.frame(0.016);
    typing(&mut rt, rune::Key::Text(said.into()));
    let mut seen = 0;
    for kept in [false, true] {
        if kept {
            typing(&mut rt, rune::Key::Enter);
        }
        let all = rt.elements();
        let part = if kept { ".comment." } else { ".draft" };
        let words = all.iter().filter(|e| !e.exiting && e.path.contains(part));
        for e in words.filter(|e| e.text.as_deref() == Some(said)) {
            let [x, _, w, h] = e.rect;
            let need = rune::text::measure(said, &[], yd_ui::theme::look::LABEL, Some(w));
            assert!(x + w <= NARROW + 0.5, "{part} runs out: {:?}", e.rect);
            assert!(
                h + 0.5 >= need.1,
                "{part} is cut: needs {need:?}, has {w} by {h}"
            );
            seen += 1;
        }
    }
    assert_eq!(seen, 2, "the draft and the kept comment");
    let all = rt.elements();
    let kept = all
        .iter()
        .filter(|e| !e.exiting && e.path.contains(".comment."));
    for e in kept.filter(|e| e.text.is_some()) {
        assert!(
            e.rect[0] + e.rect[2] <= NARROW + 0.5,
            "{:?} runs out",
            e.text
        );
    }
    Ok(())
}

/// Dogfood: a person does not know to ask for a commit before Merge into main can work.
#[test]
fn uncommitted_work_offers_to_ask_the_agent_to_commit() -> Result<(), Box<dyn Error>> {
    let (mut rt, sent) = window()?;
    {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        let one = include_str!("../../../../../fixtures/wire/approval-allow.jsonl");
        let _ = yd_core::wire::replay::play(&mut hub.model, one);
        let first = yd_core::ids::ThreadId::new("01a1de97-c166-7d2e-9ca8-5dee496589e1");
        yd_ui::shown::pick(&mut hub, WindowId(0), first);
    }
    let why = "The agent's changes are not committed yet. Ask it to commit, then merge.";
    checkout(&mut rt)?;
    let uncommitted = MergeResult {
        refused: Some(why.to_owned()),
        uncommitted: true,
        ..MergeResult::default()
    };
    offered(&mut rt, uncommitted)?;
    assert_eq!(line_of(&rt), [why, " Ask it to commit OK"].concat());
    sent.borrow_mut().clear();
    click(&mut rt, "Ask it to commit")?;
    let sent = sent.borrow();
    let asked = sent.iter().any(|effect| {
        matches!(effect, Effect::Wire(request)
            if request.line.contains("session/prompt") && request.line.contains("commit"))
    });
    assert!(asked, "no prompt to commit: {sent:?}");
    assert_eq!(line_of(&rt), "", "the line goes once asked");
    Ok(())
}

/// `yi serve` on faux/faux-1 running a turn that writes notes.txt twice and is refused a write
/// outside its folder: `tools/fixtures/chat_edits.py` recorded it.
const EDITS: &str = include_str!("../../../../../fixtures/wire/chat-edits.jsonl");

/// Dies with the chat's own edits gone from Changes once the folder shows nothing uncommitted:
/// they lead the panel, one file with both writes' diffs in order, and a refused write adds none.
#[test]
fn changes_lead_with_what_the_chat_itself_edited() -> Result<(), Box<dyn Error>> {
    let shared = Hub::new(&[], Vec::new());
    {
        let mut hub = shared.try_borrow_mut()?;
        yd_core::wire::replay::play(&mut hub.model, EDITS)?;
        let id = hub
            .model
            .wire
            .threads
            .keys()
            .next()
            .cloned()
            .ok_or("no thread")?;
        yd_ui::shown::pick(&mut hub, WindowId(0), id);
        let none = yd_core::msg::Msg::Feed(FEED, yd_core::feed::FeedEvent::Reset(Vec::new()));
        yd_core::msg::step(&mut hub.model, none);
    }
    let mut rt = Runtime::new(
        Win::new(shared, WindowId(1)),
        alone,
        (660.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let shown: Vec<String> = keys(&rt).into_iter().map(|(key, _)| key).collect();
    let rows: Vec<&str> = shown
        .iter()
        .filter_map(|key| key.strip_prefix("changes-0."))
        .filter(|key| key.starts_with("section.") || key.starts_with("row."))
        .filter(|key| !key.ends_with(".path"))
        .collect();
    assert_eq!(
        rows,
        [
            "section.0",
            "row.edit:notes.txt",
            "row.edit:notes.txt:0:0.L1",
            "row.edit:notes.txt:0:1.L2",
            "row.edit:notes.txt:1:0.L1",
            "row.edit:notes.txt:1:1.L2",
            "row.edit:notes.txt:1:2.L2",
        ],
        "{shown:?}"
    );
    let texts: Vec<String> = rt.elements().into_iter().filter_map(|e| e.text).collect();
    assert!(
        texts.iter().any(|t| t == "+3 −1"),
        "both writes counted: {texts:?}"
    );
    assert!(
        !texts.iter().any(|t| t.contains("lane.txt")),
        "a refused write changed nothing"
    );
    assert!(
        !texts.iter().any(|t| t == "Revert"),
        "the chat's edits have no revert"
    );
    Ok(())
}

/// Dies with one path edited in two checkouts drawn as two rows of one name under This turn: a
/// press on either went to the first.
#[test]
fn one_path_edited_in_two_folders_is_two_rows_of_the_turn() -> Result<(), Box<dyn Error>> {
    let in_lane = |line: &str| line.replace("$PROJECT/notes.txt", "$LANE/notes.txt");
    let lines = EDITS.split_inclusive('\n').map(|line| match line {
        line if line.contains("@@ -1,2 +1,2 @@") => in_lane(line),
        line => line.to_owned(),
    });
    let shared = Hub::new(&[], Vec::new());
    {
        let mut hub = shared.try_borrow_mut()?;
        yd_core::wire::replay::play(&mut hub.model, &lines.collect::<String>())?;
        let id = hub.model.wire.threads.keys().next().cloned();
        let id = id.ok_or("no thread")?;
        yd_ui::shown::pick(&mut hub, WindowId(0), id.clone());
        yd_core::reduce::commits::stand_in::mockup(&mut hub.model, &id);
        let state = hub.panes.get_mut::<super::State>(Some(SCENE_PANE));
        state.ok_or("no state")?.scope = Some((id, super::Scope::Turn));
    }
    let win = Win::new(shared, WindowId(1));
    let mut rt = Runtime::new(win, alone, (660.0, 900.0), Env::new(true, 1.0));
    rt.frame(0.0);
    let heads: Vec<String> = keys(&rt)
        .into_iter()
        .filter_map(|(key, _)| key.strip_prefix("changes-0.row.").map(str::to_owned))
        .filter(|key| key.ends_with("notes.txt"))
        .collect();
    assert_eq!(
        heads,
        ["edit:notes.txt", "tree:$LANE:notes.txt"],
        "{heads:?}"
    );
    Ok(())
}

/// Dies with the list of changed files empty after going back with the conversation alone: the
/// files are as the calls left them, whichever branch made those.
#[test]
fn going_back_past_an_edit_keeps_its_file_among_the_changed() -> Result<(), Box<dyn Error>> {
    let mut model = yd_core::model::Model::default();
    yd_core::wire::replay::play(&mut model, EDITS)?;
    let shown = |model: &yd_core::model::Model| -> Result<_, Box<dyn Error>> {
        let thread = model.wire.threads.values().next().ok_or("no thread")?;
        let files = super::edits::edits(thread);
        let paths: Vec<String> = files.iter().map(|file| file.path.clone()).collect();
        Ok((thread.transcript.messages.len(), paths))
    };
    let written = vec!["notes.txt".to_owned()];
    assert_eq!(shown(&model)?.1, written);
    let at = yd_core::ids::Millis(1);
    let why = yd_core::wire::event::Down::Closed("the phone slept".to_owned());
    let down = yd_core::wire::event::WireEvent::Down { at, why };
    yd_core::msg::step(&mut model, yd_core::msg::Msg::Wire(down));
    // What a returning app is sent once another went back to the prompt: a leaf, nothing new.
    let line = r#"{"dir": "recv", "frame": {"jsonrpc": "2.0", "method": "session/update", "params":
        {"sessionId": "01a272f4-38ed-71d6-912c-681ee919cc7d", "update": {"sessionUpdate":
        "_yi/replay", "from": 99, "entries": [], "leafId": "01a272f4-395c-7da9-8065-0ec65123cba1",
        "stats": {}}}}}"#;
    yd_core::wire::replay::play_line(&mut model, line)?;
    assert_eq!(shown(&model)?, (1, written));
    Ok(())
}

/// The scene's pane on [`EDITS`]'s chat with the feed's rows `rows`, and its effects.
fn edited_with(rows: Vec<yd_core::row::Row>) -> Result<(Runtime<Win>, Sent, u64), Box<dyn Error>> {
    let shared = Hub::new(&[], Vec::new());
    let sent: Sent = Rc::default();
    let born = {
        let mut hub = shared.try_borrow_mut()?;
        yd_core::wire::replay::play(&mut hub.model, EDITS)?;
        let thread = hub.model.wire.threads.values().next().ok_or("no thread")?;
        let born = super::born(thread);
        let id = thread.id.clone();
        yd_ui::shown::pick(&mut hub, WindowId(0), id);
        let rows = rows
            .into_iter()
            .map(|row| {
                let at = row.words("at").and_then(|at| at.parse::<i64>().ok());
                match at {
                    Some(at) => row.text("at", born.saturating_add_signed(at).to_string()),
                    None => row,
                }
            })
            .collect();
        let reset = yd_core::msg::Msg::Feed(FEED, yd_core::feed::FeedEvent::Reset(rows));
        yd_core::msg::step(&mut hub.model, reset);
        let into = sent.clone();
        hub.set_sink(move |effect| into.borrow_mut().push(effect));
        born
    };
    let mut rt = Runtime::new(
        Win::new(shared, WindowId(1)),
        alone,
        (660.0, 900.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    Ok((rt, sent, born))
}

/// A commit row as the source sends it, `at` seconds after the chat began.
/// A commit `at` seconds after the chat began; one after it is the chat's checkout's own.
fn commit_row(sha: &str, subject: &str, at: i64) -> yd_core::row::Row {
    yd_core::row::Row::new(format!("commit:{sha}"))
        .text("subject", subject)
        .text("at", at.to_string())
        .text("files", "1")
        .cell("ahead", yd_core::row::Value::Flag(at > 0))
}

/// The words of the `nth` section's heading, as drawn.
fn heading(rt: &Runtime<Win>, nth: u8) -> Option<String> {
    let key = format!("changes-0.section.{nth}");
    rt.elements()
        .into_iter()
        .filter(|e| e.path.contains(&key))
        .find_map(|e| e.text)
}

/// Dies with "Commits in this chat" over main's own merges. The real chat 01a2712f made no
/// commit: its checkout sat at its base e12f00404, and git listed what main had merged before.
#[test]
fn a_chat_that_made_no_commit_lists_the_folders_recent_ones_as_such() -> Result<(), Box<dyn Error>>
{
    // The lane's own `git log -3`, at its seconds after the chat's id was minted; none is ahead.
    let real = [
        ("e12f00404", "Record the change files main landed", 71_219),
        (
            "374c003d5",
            "Merge pull request 'List a chat's commits in Changes' (#3039)",
            70_318,
        ),
        ("89cbe292f", "Record the change files main landed", 69_118),
    ];
    let mut rows: Vec<yd_core::row::Row> = real
        .iter()
        .map(|(sha, subject, at)| {
            commit_row(sha, subject, *at).cell("ahead", yd_core::row::Value::Flag(false))
        })
        .collect();
    rows.push(commits_row(true));
    let (mut rt, _, _) = edited_with(rows)?;
    {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        let thread = hub.model.wire.threads.values_mut().next();
        // Seen in the app: the whole path of a deep checkout ran past the pane's edge.
        thread.ok_or("no thread")?.cwd = "/work/yi/.yi/trees/019fb48d/atlas é".to_owned();
    }
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    assert_eq!(
        heading(&rt, 1).as_deref(),
        Some("Recent commits in atlas é")
    );
    let shown = sections(&rt);
    assert!(
        shown.iter().any(|key| key == "commit.e12f00404"),
        "{shown:?}"
    );
    Ok(())
}

/// Dies with a checkout's committed files headed as uncommitted: its feed reads it against where
/// it left its base.
#[test]
fn what_a_checkout_changed_since_its_base_is_not_called_uncommitted() -> Result<(), Box<dyn Error>>
{
    let checkout = yd_core::row::Row::new("repo")
        .text("branch", "yi/1")
        .text("base", "main")
        .text("commit", "1bb1bb1");
    let words = [
        (checkout.clone(), "All changes since main"),
        (
            checkout.text("branch", "main"),
            "Uncommitted in the working folder",
        ),
    ];
    for (repo, words) in words {
        let change = yd_core::row::Row::new("change:todo é.txt")
            .text("status", "M")
            .text(
                "patch",
                "diff --git a/t b/t\n--- a/t\n+++ b/t\n@@ -1 +1,2 @@\n one\n+two\n",
            );
        let (rt, _, _) = edited_with(vec![repo, change])?;
        assert_eq!(heading(&rt, 2).as_deref(), Some(words));
    }
    Ok(())
}

fn commits_row(more: bool) -> yd_core::row::Row {
    yd_core::row::Row::new("commits").cell("more", yd_core::row::Value::Flag(more))
}

/// The pane's section, commit and file rows, top to bottom.
fn sections(rt: &Runtime<Win>) -> Vec<String> {
    let shown = keys(rt).into_iter().map(|(key, _)| key);
    let shown = shown.filter_map(|key| key.strip_prefix("changes-0.").map(str::to_owned));
    let parts = ["section.", "commit.", "commits.", "row."];
    let kept = shown.filter(|key| parts.iter().any(|part| key.starts_with(part)));
    kept.filter(|key| !key.ends_with(".path") && !key.contains(".L"))
        .collect()
}

fn ran(sent: &Sent) -> Vec<(yd_core::ids::CommandId, Option<String>)> {
    let sent = sent.borrow();
    let runs = sent.iter().filter_map(|effect| match effect {
        Effect::Source(feed, SourceCmd::Run(run)) if *feed == FEED => {
            Some((run.command, run.text.clone()))
        }
        _ => None,
    });
    runs.collect()
}

/// Dies with the chat's commits left out, older ones shown, or one that opens no diff: they sit
/// between its edits and the uncommitted, newest first, and a press opens one's patch under it.
#[test]
fn changes_list_the_commits_made_in_the_chat_between_its_edits_and_the_uncommitted()
-> Result<(), Box<dyn Error>> {
    use yd_core::command::tools::changes::{COMMIT_OPEN, COMMITS_MORE};
    let change = yd_core::row::Row::new("change:todo.txt")
        .text("status", "M")
        .text("added", "1")
        .text("removed", "0")
        .text("patch", "diff --git a/todo.txt b/todo.txt\n--- a/todo.txt\n+++ b/todo.txt\n@@ -1 +1,2 @@\n one\n+two\n");
    let rows = vec![
        commit_row("0aa0aa0", "Before the chat", -3600),
        commit_row("1bb1bb1", "Write the notes", 60),
        commit_row("2cc2cc2", "Fix the notes", 120),
        commit_row("4dd4dd4", "Merge main", 30).cell("ahead", yd_core::row::Value::Flag(false)),
        commits_row(false),
        change.clone(),
    ];
    let (mut rt, sent, _) = edited_with(rows)?;
    let shown = sections(&rt);
    let at = |key: &str| shown.iter().position(|k| k == key);
    let order = [
        at("section.0"),
        at("section.1"),
        at("commit.2cc2cc2"),
        at("commit.1bb1bb1"),
        at("section.2"),
        at("row.todo.txt"),
    ];
    assert!(order.iter().all(Option::is_some), "{shown:?}");
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{shown:?}");
    assert_eq!(at("commit.0aa0aa0"), None, "a commit from before the chat");
    assert_eq!(
        at("commit.4dd4dd4"),
        None,
        "main's merge inside the chat's window is not the chat's commit"
    );
    assert_eq!(at("commits.more"), None, "no more to show");
    let [x, y, w, h] = keys(&rt)
        .into_iter()
        .find(|(key, _)| key == "changes-0.commit.2cc2cc2")
        .ok_or("no commit row")?
        .1;
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(ran(&sent), [(COMMIT_OPEN, Some("2cc2cc2".to_owned()))]);
    let patch = "diff --git a/notes.txt b/notes.txt\nindex 1b2c3d4..5e6f7a8 100644\n--- a/notes.txt\n+++ b/notes.txt\n@@ -1 +1 @@\n-hello\n+hello, world\n";
    let read = commit_row("2cc2cc2", "Fix the notes", 120)
        .text("at", "")
        .text("patch", patch);
    {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        let born = hub
            .model
            .wire
            .threads
            .values()
            .next()
            .map(super::born)
            .unwrap_or(0);
        let read = read.text("at", born.saturating_add(120).to_string());
        let upsert = yd_core::msg::Msg::Feed(FEED, yd_core::feed::FeedEvent::Upsert(read));
        yd_core::msg::step(&mut hub.model, upsert);
    }
    rt.invalidate();
    rt.frame(1.0 / 60.0);
    let shown = sections(&rt);
    let at = |key: &str| shown.iter().position(|k| k == key);
    let (open, file, next) = (
        at("commit.2cc2cc2"),
        at("row.commit:2cc2cc2:notes.txt"),
        at("commit.1bb1bb1"),
    );
    assert!(
        open < file && file < next && file.is_some(),
        "its diff under it: {shown:?}"
    );
    let (mut rt, sent, _) = edited_with(vec![
        commit_row("1bb1bb1", "Write the notes", 60),
        commits_row(true),
    ])?;
    let [x, y, w, h] = keys(&rt)
        .into_iter()
        .find(|(key, _)| key == "changes-0.commits.more")
        .ok_or("no Show more")?
        .1;
    rt.pointer_down(x + w / 2.0, y + h / 2.0);
    rt.pointer_up(x + w / 2.0, y + h / 2.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(ran(&sent), [(COMMITS_MORE, None)]);
    Ok(())
}

/// A patch of `path` with `lines` new lines.
fn grown(path: &str, lines: u32) -> String {
    let words: String = (1..=lines).map(|n| format!("+línea {n}\n")).collect();
    format!(
        "diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n@@ -0,0 +1,{lines} @@\n{words}"
    )
}

fn uncommitted(path: &str, lines: u32) -> yd_core::row::Row {
    yd_core::row::Row::new(format!("change:{path}"))
        .text("status", "M")
        .text("added", lines.to_string())
        .text("removed", "0")
        .text("patch", grown(path, lines))
}

fn place(rt: &Runtime<Win>, key: &str) -> Result<[f32; 4], Box<dyn Error>> {
    let found = keys(rt).into_iter().find(|(k, _)| k == key);
    Ok(found.ok_or(format!("no {key} in sight"))?.1)
}

/// Presses the chip of the file on `row`, and says how far under the list's top its header is.
fn show(rt: &mut Runtime<Win>, row: &str) -> Result<f32, Box<dyn Error>> {
    tap(rt, &format!("changes-0.chip.{row}"), |rt| {
        settle(rt, 60, 1.0 / 60.0)
    })?;
    let header = place(rt, &format!("changes-0.row.{row}"))?;
    Ok(header[1] - place(rt, "changes-0.rows")?[1])
}

/// The chips that are lit: the ones filled as the pressed one is.
fn lit(rt: &Runtime<Win>) -> Vec<String> {
    let Ok(on) = rt
        .state
        .hub
        .try_borrow()
        .map(|hub| hub.model.tokens.selected)
    else {
        return Vec::new();
    };
    let all = rt.elements().into_iter();
    all.filter(|e| e.fill == super::colour(on))
        .filter_map(|e| Some(e.key?.strip_prefix("changes-0.chip.")?.to_owned()))
        .collect()
}

/// Dies with a press on a file's chip leaving the file before it on screen: each section names
/// its rows apart, so one path in all three is three rows.
#[test]
fn a_press_on_a_files_chip_brings_that_file_to_the_top() -> Result<(), Box<dyn Error>> {
    let patch = [grown("notes.txt", 80), grown("día.txt", 80)].concat();
    let (mut rt, _, _) = edited_with(vec![
        commit_row("2cc2cc2", "Fix the notes", 120).text("patch", patch),
        commits_row(false),
        uncommitted("notes.txt", 80),
        uncommitted("todo.txt", 80),
        uncommitted("last.txt", 80),
    ])?;
    click(&mut rt, "Fix the notes")?;
    // The commit's own chips push the later ones along: they rest before a press.
    settle(&mut rt, 60, 1.0 / 60.0);
    // Down and back up, so every press has to move the list.
    for row in [
        "todo.txt",
        "edit:notes.txt",
        "commit:2cc2cc2:día.txt",
        "notes.txt",
        "commit:2cc2cc2:notes.txt",
    ] {
        let under = show(&mut rt, row)?;
        assert!(under.abs() <= 1.0, "{row} is {under} under the top");
        assert_eq!(lit(&rt), [row], "one path has three chips, and one is on");
    }
    Ok(())
}

/// Dies with Changes in the menu of a file the chat alone edited, as once it is committed, leaving
/// the list on another file.
#[test]
fn a_files_menu_finds_it_among_the_chats_own_edits() -> Result<(), Box<dyn Error>> {
    let rows = ["a.rs", "b.rs", "c.rs"].map(|path| uncommitted(path, 80));
    for (path, row, all) in [
        ("notes.txt", "edit:notes.txt", rows.to_vec()),
        (
            "notes.txt",
            "notes.txt",
            [&rows[..], &[uncommitted("notes.txt", 80)]].concat(),
        ),
        ("c.rs", "c.rs", rows.to_vec()),
    ] {
        let (mut rt, _, _) = edited_with(all)?;
        show(&mut rt, "b.rs")?;
        rt.update(move |win, tx| super::find(win, tx, path));
        settle(&mut rt, 60, 1.0 / 60.0);
        assert_eq!(lit(&rt), [row]);
        let under = place(&rt, &format!("changes-0.row.{row}"))?[1];
        let under = under - place(&rt, "changes-0.rows")?[1];
        assert!(under.abs() <= 1.0, "{row} is {under} under the top");
    }
    Ok(())
}

/// Dies with the chips of new files finding nothing: as many files with as many lines as the ones
/// before them kept the old rows.
#[test]
fn chips_find_their_files_after_others_of_the_same_length_took_their_place()
-> Result<(), Box<dyn Error>> {
    let (mut rt, _, _) = edited_with(vec![uncommitted("a.rs", 80), uncommitted("b.rs", 80)])?;
    show(&mut rt, "b.rs")?;
    let rows = vec![uncommitted("p.rs", 80), uncommitted("q.rs", 80)];
    {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        let reset = yd_core::msg::Msg::Feed(FEED, yd_core::feed::FeedEvent::Reset(rows));
        yd_core::msg::step(&mut hub.model, reset);
    }
    rt.invalidate();
    settle(&mut rt, 60, 1.0 / 60.0);
    assert_eq!(lit(&rt), ["edit:notes.txt"], "the pressed file is gone");
    // Before a press: a menu on a line reads its file from the row.
    place(&rt, "changes-0.row.q.rs")?;
    let under = show(&mut rt, "p.rs")?;
    assert!(under.abs() <= 1.0, "p.rs is {under} under the top");
    Ok(())
}

/// Dies with a press on one checkout's copy of a file showing the other's, and with the pressed
/// one turning into another when an earlier edit is told late, as after a lost connection.
#[test]
fn one_path_edited_in_two_checkouts_is_two_chips_and_two_places() -> Result<(), Box<dyn Error>> {
    use yd_core::reduce::turns::{CallId, Content};
    let (mut rt, _, _) = edited_with(vec![uncommitted("last.txt", 80)])?;
    let edit = |rt: &mut Runtime<Win>, slot: u64, order: u64| -> Result<(), Box<dyn Error>> {
        {
            let mut hub = rt.state.hub.try_borrow_mut()?;
            let thread = hub.model.wire.threads.values_mut().next();
            let tools = &mut thread.ok_or("no thread")?.transcript.tools;
            let wrote = tools.values().find(|c| c.details.get("patch").is_some());
            let mut call = wrote.cloned().ok_or("no write")?;
            call.id = CallId::new(format!("slot-{slot}"));
            call.order = order;
            let patch = grown(&format!("/home/ana/.yi/lanes/aa/{slot}/src/lib.rs"), 80);
            let details = call.details.as_object_mut().ok_or("no details")?;
            details.insert("patch".to_owned(), patch.into());
            if let Some(Content::Text { text, .. }) = call.output.first_mut() {
                *text = "[src/lib.rs#abcd]\n".to_owned();
            }
            tools.insert(call.id.clone(), call);
        }
        rt.invalidate();
        settle(rt, 60, 1.0 / 60.0);
        Ok(())
    };
    edit(&mut rt, 27, 1_000)?;
    edit(&mut rt, 28, 1_001)?;
    let first = "tree:checkout 27:src/lib.rs";
    for (row, slot) in [("tree:checkout 28:src/lib.rs", "28"), (first, "27")] {
        let under = show(&mut rt, row)?;
        assert!(under.abs() <= 1.0, "{row} is {under} under the top");
        assert_eq!(lit(&rt), [row]);
        let top = place(&rt, &format!("changes-0.row.{row}"))?[1];
        let named = rt.elements().into_iter().any(|e| {
            e.text.as_deref() == Some(&format!("in checkout {slot}"))
                && (e.rect[1] - top).abs() < 20.0
        });
        assert!(named, "{row} is not checkout {slot}'s");
    }
    edit(&mut rt, 26, 0)?;
    assert_eq!(
        lit(&rt),
        [first],
        "an earlier edit took the pressed one's place"
    );
    let hub = rt.state.hub.try_borrow()?;
    let key = "changes-0.row.tree:checkout 27:src/lib.rs:0:3.L4";
    let thing = super::thing_at(&hub, SCENE_PANE, key).ok_or("no line")?;
    assert_eq!(thing.address.id(), "src/lib.rs");
    Ok(())
}

/// Dies with a press that shows nothing: a short file at the end cannot come to the top, so its
/// header is marked, and a chip past the bar's edge is reached by scrolling the bar.
#[test]
fn a_short_last_file_is_marked_and_a_chip_past_the_edge_is_reached() -> Result<(), Box<dyn Error>> {
    let named = |n: usize| format!("src/some_module_{n}.rs");
    let rows = (0..14).map(|n| uncommitted(&named(n), 5)).collect();
    let (mut rt, _, _) = edited_with(rows)?;
    settle(&mut rt, 60, 1.0 / 60.0);
    let [x, y, w, h] = place(&rt, "changes-0.files")?;
    rt.wheel_xy(x + w / 2.0, y + h / 2.0, -4000.0, 0.0);
    settle(&mut rt, 60, 1.0 / 60.0);
    let [at, _, wide, _] = place(&rt, &format!("changes-0.chip.{}", named(13)))?;
    assert!(
        at >= x && at + wide <= x + w + 1.0,
        "{at} + {wide} past {x} + {w}"
    );
    let fill = |rt: &Runtime<Win>, n: usize| {
        let key = format!("changes-0.row.{}", named(n));
        let all = rt.elements();
        all.into_iter()
            .find(|e| e.key.as_ref() == Some(&key))
            .map(|e| e.fill)
    };
    show(&mut rt, &named(13))?;
    assert_ne!(fill(&rt, 13), fill(&rt, 12), "the pressed file is marked");
    Ok(())
}

/// Dies with every patch parsed again at each redraw, which a chat being written asks for some
/// sixty times a second: files that did not change are the same ones, not equal ones.
#[test]
fn a_redraw_with_nothing_changed_parses_no_patch_again() -> Result<(), Box<dyn Error>> {
    let (mut rt, _) = window()?;
    let of = |rt: &Runtime<Win>| -> Result<super::Files, Box<dyn Error>> {
        let hub = rt.state.hub.try_borrow()?;
        Ok(super::files(hub.model.tables.get(FEED)))
    };
    let (first, again) = (of(&rt)?, of(&rt)?);
    assert!(!first.is_empty());
    assert!(Rc::ptr_eq(&first, &again), "parsed again");
    checkout(&mut rt)?;
    assert!(!Rc::ptr_eq(&first, &of(&rt)?), "a new feed is read");
    Ok(())
}

/// Dies with a phone's diff set at the size of its chat: a line of it is 16 points of the glass
/// and as many characters fit across as a phone's editor shows.
#[test]
fn a_phones_diff_line_is_small() {
    let mac = yd_core::tokens::Tokens::default();
    let phone = yd_ui::theme::scale::phone(mac.clone(), 1.0);
    let k = yd_ui::theme::scale::zoom(&phone);
    let face = yd_ui::theme::scale::code_line(&phone);
    let glass = (face.size * k, face.line_px() * k);
    assert!(
        (10.5..11.5).contains(&glass.0) && glass.1 < 16.5,
        "{glass:?}"
    );
    let desk = yd_ui::theme::scale::code_line(&mac);
    assert_eq!((desk.size, desk.line_px()), (10.5, mac.line));
}

/// Dies with a phone's Merge button taller than the bar it sits in, cut above and over the diff
/// below: seen on the owner's own session.
#[test]
fn a_phones_merge_button_is_whole_inside_its_bar() -> Result<(), Box<dyn Error>> {
    let (mut rt, _) = window()?;
    {
        let mut hub = rt.state.hub.try_borrow_mut()?;
        let mac = hub.model.tokens.clone();
        hub.model.tokens = yd_ui::theme::scale::phone(mac, 1.0);
    }
    rt.set_viewport((320.0, 700.0), 1.0);
    checkout(&mut rt)?;
    // The bar grows to its new size over some frames.
    for _ in 0..60 {
        rt.frame(0.016);
    }
    let all = keys(&rt);
    let of = |key: &str| all.iter().find(|(k, _)| k == key).map(|(_, rect)| *rect);
    let bar = of("changes-0.chips").ok_or("no bar")?;
    let button = of("changes-0.merge").ok_or("no merge button")?;
    let inside = button[1] >= bar[1] && button[1] + button[3] <= bar[1] + bar[3];
    assert!(inside, "the button {button:?} runs out of its bar {bar:?}");
    Ok(())
}
