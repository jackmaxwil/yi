//! What a person searching a folder would notice if it broke, on Rune's in-process runtime. The
//! server's answers are the ones a real one was recorded giving.

use std::cell::RefCell;
use std::error::Error;
use std::rc::Rc;

use rune::{Cx, El, Env, Key, Runtime, col};
use yd_core::address::attach::MAX_ATTACHED;
use yd_core::ids::{Millis, ThreadId, WindowId};
use yd_core::msg::{Effect, Msg, step};
use yd_core::pane::PaneKind;
use yd_core::reduce::searches::{Query, SearchAct, stand_in};
use yd_core::wire::event::{Down, WireEvent};
use yd_ui::grid_view::view::alone;
use yd_ui::pane::{PaneDef, SCENE_PANE, Stage};
use yd_ui::theme::look::CODE_LINE;
use yd_ui::theme::scale::{phone, zoom};
use yd_ui::win::{Hub, Win, field};

use super::scenes::{asked, changed, chosen, told};
use super::{DEF, FIND, IN, REPLACE, SKIP, State, follow, meta};
use crate::code_view::edit::scenes::{THREAD, listed};
use crate::test_support::{press, tap};

type Check = Result<(), Box<dyn Error>>;

static DEFS: &[&PaneDef] = &[&DEF];

fn root(win: &Win, cx: &mut Cx<Win>) -> El {
    match win.hub.try_borrow() {
        Ok(hub) => alone(win, &hub, cx, PaneKind::Search),
        Err(_) => col(),
    }
}

struct Desk {
    rt: Runtime<Win>,
    asks: Rc<RefCell<Vec<Effect>>>,
    /// The asks sent, as the server read them.
    heard: Vec<String>,
    /// The server's own answer to every search, in place of the recorded one.
    says: Option<String>,
    now: u64,
}

impl Desk {
    fn open(setup: impl FnOnce(&mut Hub)) -> Result<Desk, Box<dyn Error>> {
        Self::sized((700.0, 520.0), setup)
    }

    fn sized(size: (f32, f32), setup: impl FnOnce(&mut Hub)) -> Result<Desk, Box<dyn Error>> {
        let hub = Hub::new(DEFS, Vec::new());
        let asks = Rc::<RefCell<Vec<Effect>>>::default();
        {
            let mut hub = hub.try_borrow_mut()?;
            hub.stage = Stage::Pane(PaneKind::Search);
            setup(&mut hub);
            let sink = asks.clone();
            hub.set_sink(move |effect| sink.borrow_mut().push(effect));
        }
        let win = Win::new(hub, WindowId(0));
        let mut desk = Desk {
            rt: Runtime::new(win, root, size, Env::new(true, 1.0)),
            asks,
            heard: Vec::new(),
            says: None,
            now: 10_000,
        };
        desk.pass(100)?;
        Ok(desk)
    }

    /// Lets `ms` go by, polling and answering as the app and its server do.
    fn pass(&mut self, ms: u64) -> Check {
        for _ in 0..ms.div_ceil(16) {
            self.now += 16;
            let now = Millis(self.now);
            self.rt.update(move |win, tx| _ = follow(win, tx, now));
            self.rt.frame(0.016);
            let asked = std::mem::take(&mut *self.asks.borrow_mut());
            let hub = self.rt.state.hub.clone();
            let model = &mut hub.try_borrow_mut()?.model;
            self.heard
                .extend(asked.iter().filter_map(|effect| match effect {
                    Effect::Wire(request) => Some(request.line.clone()),
                    _ => None,
                }));
            match &self.says {
                Some(body) => stand_in::answer_with(model, asked, body),
                None => stand_in::answer(model, asked),
            }
        }
        Ok(())
    }

    fn tap(&mut self, key: &str) -> Check {
        tap(&mut self.rt, key, |rt| _ = rt.frame(0.016))?;
        self.pass(100)
    }

    fn typed(&mut self, words: &str) -> Check {
        for c in words.chars() {
            press(&mut self.rt, Key::Text(c.to_string()), false);
        }
        self.pass(300)
    }

    fn words(&self) -> Vec<String> {
        let all = self.rt.elements();
        let live = all.iter().filter(|e| !e.exiting);
        live.filter_map(|e| e.text.as_deref().map(str::to_owned))
            .collect()
    }

    fn says(&self, words: &str) -> bool {
        self.words().iter().any(|text| text == words)
    }

    fn rect(&self, key: &str) -> Option<[f32; 4]> {
        let all = self.rt.elements();
        let mut live = all.iter().filter(|e| !e.exiting);
        Some(live.find(|e| e.key.as_deref() == Some(key))?.rect)
    }

    fn field(&self, name: &'static str) -> &str {
        let edit = self.rt.state.edits.get(&field(SCENE_PANE, name));
        edit.map_or("", |edit| &edit.text)
    }
}

/// Dies with a field or a switch that is not sent, a tick that does not count, a Replace that
/// sends the line left out, or an Undo that does not come back.
#[test]
fn typed_words_are_found_left_out_replaced_and_put_back() -> Check {
    let mut desk = Desk::open(listed)?;
    desk.tap("search-0.find")?;
    assert_eq!(desk.rt.core().focused_editable_autocorrect(), Some(false));
    desk.typed("LIMIT")?;
    desk.tap("search-0.switch.Aa")?;
    desk.tap("search-0.switch.Word")?;
    desk.tap("search-0.replace")?;
    desk.typed("UPLOAD_LIMIT")?;
    desk.tap("search-0.skip")?;
    desk.typed("target")?;
    let last = desk.heard.last().ok_or("nothing asked")?;
    for sent in [
        r#""query":"LIMIT""#,
        r#""replace":"UPLOAD_LIMIT""#,
        r#""case":true"#,
        r#""word":true"#,
        r#""exclude":"target""#,
    ] {
        assert!(last.contains(sent), "{sent} in {last}");
    }
    assert!(desk.says("6 of 6"));
    assert!(desk.says("const LIMIT UPLOAD_LIMIT: u32 = 30;"));

    desk.tap("search-0.file.README.md.tick")?;
    assert!(desk.says("5 of 6"));
    assert!(desk.says("LIMIT sets how many uploads a user gets."));
    assert!(desk.rect("search-0.add").is_some());
    let press = "search-0.replace.press";
    tap(&mut desk.rt, press, |rt| _ = rt.frame(0.016))?;
    desk.rt.frame(0.016);
    assert!(
        desk.rect("search-0.add").is_none(),
        "they are being changed"
    );
    desk.pass(100)?;
    let change = desk.heard.iter().find(|ask| ask.contains("_yi/edits"));
    let (_, keep) = change
        .and_then(|change| change.split_once(r#""keep":["#))
        .ok_or("no change sent")?;
    let keep = keep.split(']').next().unwrap_or_default();
    assert_eq!(keep.split(',').count(), 5, "{keep}");
    assert!(!keep.contains("README"));
    assert!(desk.says("Replaced 5 in 3 files"));
    assert!(
        desk.rect("search-0.replace.press").is_none(),
        "not a second time"
    );
    assert!(desk.rect("search-0.foot").is_none(), "one bar, not two");
    desk.tap("search-0.undo")?;
    assert!(desk.says("Put back 5 in 3 files"));
    assert!(desk.rect("search-0.undo").is_none());
    Ok(())
}

/// Dies with the lines out of the keyboard's reach.
#[test]
fn the_keyboard_goes_to_the_lines_drops_one_and_replaces() -> Check {
    let mut desk = Desk::open(chosen)?;
    desk.tap("search-0.find")?;
    press(&mut desk.rt, Key::Down, false);
    desk.pass(100)?;
    press(&mut desk.rt, Key::Text(" ".to_owned()), false);
    desk.pass(100)?;
    assert!(
        desk.says("6 of 6"),
        "the first line, the README's, is kept again"
    );
    press(&mut desk.rt, Key::Text(" ".to_owned()), true);
    desk.pass(100)?;
    assert!(desk.says("6 of 6"), "with ⌘ held it is no press of Space");
    press(&mut desk.rt, Key::Enter, true);
    desk.pass(100)?;
    assert!(desk.says("Replaced 5 in 3 files"));
    Ok(())
}

/// Dies with a file that changed after a line of it was left out ticked again, or not said to
/// have changed.
#[test]
fn a_file_changed_since_it_was_ticked_waits_to_be_ticked_again() -> Check {
    let mut desk = Desk::open(changed)?;
    assert!(desk.says("changed"));
    assert!(desk.says("3 of 6"));
    desk.tap("search-0.file.src/middleware/rate_limit.rs.tick")?;
    assert!(!desk.says("changed"));
    assert!(desk.says("5 of 6"));
    Ok(())
}

/// Dies with fields that do not hold what the lines answer: a session's words come back with it.
#[test]
fn the_fields_hold_the_words_of_the_session_shown() -> Check {
    let desk = Desk::open(chosen)?;
    let held = [FIND, REPLACE, IN, SKIP].map(|name| desk.field(name));
    assert_eq!(held, ["LIMIT", "UPLOAD_LIMIT", "", "target, *.lock"]);
    Ok(())
}

/// Dies with a line attached twice, or lines past what one message holds dropped without a word.
#[test]
fn ticked_lines_go_on_the_next_message_up_to_what_it_holds() -> Check {
    let mut desk = Desk::open(chosen)?;
    desk.tap("search-0.add")?;
    let attached = |desk: &Desk| -> Result<Vec<String>, Box<dyn Error>> {
        let hub = desk.rt.state.hub.try_borrow()?;
        let things = hub.model.attached.things.iter();
        Ok(things.map(|thing| thing.address.to_string()).collect())
    };
    let first = attached(&desk)?;
    assert_eq!(first.len(), 5);
    assert_eq!(first[0], "yi://lines/src/middleware/rate_limit.rs#L3");
    desk.tap("search-0.add")?;
    assert_eq!(attached(&desk)?, first, "pressed again it changes nothing");

    let hit = |line: usize| {
        let at = line * 9;
        format!(
            r#"{{"line":{line},"at":{at},"text":"日本 x","ranges":[{{"at":{},"cut":1}}]}}"#,
            at + 7
        )
    };
    let hits: Vec<String> = (1..=MAX_ATTACHED + 1).map(hit).collect();
    desk.says = Some(format!(
        r#"{{"result":{{"ms":3,"files":[{{"path":"many.md","hash":"h","hits":[{}]}}]}}}}"#,
        hits.join(",")
    ));
    desk.tap("search-0.find")?;
    desk.typed("x")?;
    desk.tap("search-0.add")?;
    assert_eq!(attached(&desk)?.len(), MAX_ATTACHED);
    assert!(desk.says("7 of 13 attached: a message holds 12 things"));
    Ok(())
}

/// Dies with a pane that sits on "Searching…" where the server cannot search or the pattern is
/// broken, or a cut answer that does not say so.
#[test]
fn a_refusal_and_a_cut_are_said_where_the_lines_would_be() -> Check {
    let mut desk = Desk::open(chosen)?;
    desk.tap("search-0.switch..*")?;
    desk.pass(300)?;
    assert!(desk.says("Not a pattern: unclosed group"));
    desk.says = Some(r#"{"error":{"code":-32601,"message":"no"}}"#.to_owned());
    desk.tap("search-0.switch..*")?;
    desk.pass(300)?;
    assert!(desk.says("This Yi is too old to search files. Update Yi there, then search again."));
    let cut = "[…] 5000 matches listed (SEARCH_TOTAL 5000); narrow the search to see the others";
    desk.says = Some(format!(r#"{{"result":{{"files":[],"cut":["{cut}"]}}}}"#));
    desk.tap("search-0.switch.Word")?;
    desk.pass(300)?;
    assert!(desk.says(cut));
    Ok(())
}

/// Dies with a Replace offered while the server is gone, where a press would change nothing.
#[test]
fn with_no_server_the_lines_stay_and_nothing_offers_to_change_them() -> Check {
    let mut desk = Desk::open(chosen)?;
    assert!(desk.rect("search-0.replace.press").is_some());
    let why = Down::NoServer;
    let at = Millis(desk.now);
    let gone = Msg::Wire(WireEvent::Down { at, why });
    step(&mut desk.rt.state.hub.try_borrow_mut()?.model, gone);
    desk.pass(100)?;
    assert!(desk.says("Yi is not running"));
    assert!(desk.says("const LIMIT UPLOAD_LIMIT: u32 = 30;"));
    assert!(desk.rect("search-0.replace.press").is_none());
    desk.tap("search-0.switch.Aa")?;
    assert!(
        desk.says("const LIMIT UPLOAD_LIMIT: u32 = 30;"),
        "until it is back"
    );
    Ok(())
}

/// Dies with a file found deep in the folders named only by the start of its path.
#[test]
fn a_long_path_is_whole_over_its_lines() -> Check {
    const DEEP: &str =
        "crates/runtime/src/permission/scope/fixtures/日本/a_file_with_a_long_name.rs";
    for small in [true, false] {
        let mut desk = Desk::sized((393.0, 700.0), |hub| {
            listed(hub);
            if small {
                hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
            }
        })?;
        let hit = r#"{"line":1,"at":0,"text":"x","ranges":[{"at":0,"cut":1}]}"#;
        desk.says = Some(format!(
            r#"{{"result":{{"ms":3,"files":[{{"path":"{DEEP}","hash":"h","hits":[{hit}]}}]}}}}"#
        ));
        desk.tap("search-0.find")?;
        desk.typed("x")?;
        let all = desk.rt.elements();
        let mut said = all.iter().filter(|e| e.text.as_deref() == Some(DEEP));
        let [x, _, w, h] = said.next().ok_or("no path")?.rect;
        let one = rune::text::advance(DEEP, CODE_LINE);
        assert!(one > w && x + w <= 393.0, "{one} in {w}, small: {small}");
        let [_, y, _, row] = desk.rect(&format!("search-0.file.{DEEP}")).ok_or("row")?;
        assert!(h > 1.5 * CODE_LINE.line_px() && row >= h, "{h} in {row}");
        let [_, under, ..] = desk
            .rect(&format!("search-0.hit.{DEEP}:1"))
            .ok_or("no line")?;
        assert!(under >= y + row - 0.5, "the line stands under it");
    }
    Ok(())
}

/// Dies with a phone whose lines are one cut row, or whose ticks and switches a finger misses.
#[test]
fn a_phone_reads_each_line_before_and_after_and_every_press_fits_a_finger() -> Check {
    let mut desk = Desk::sized((393.0, 700.0), |hub| {
        chosen(hub);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    })?;
    assert!(desk.says("const LIMIT: u32 = 30;"));
    assert!(desk.says("const UPLOAD_LIMIT: u32 = 30;"));
    let k = zoom(&desk.rt.state.hub.try_borrow()?.model.tokens.clone());
    for key in [
        "search-0.switch.Aa",
        "search-0.switch..*",
        "search-0.file.README.md.tick",
        "search-0.hit.src/routes/upload.rs:24.tick",
        "search-0.add",
        "search-0.replace.press",
    ] {
        let [_, _, w, h] = desk.rect(key).ok_or(key)?;
        assert!(w * k >= 43.9 && h * k >= 43.9, "{key} is {w}x{h}");
    }
    desk.tap("search-0.hit.src/routes/upload.rs:24.tick")?;
    assert!(desk.says("4 of 6"));
    Ok(())
}

/// Dies with a phone's first line found under two rows nobody filled, or with no way to them.
#[test]
fn a_phone_shows_the_other_fields_once_asked_or_filled() -> Check {
    let small = |hub: &mut Hub| hub.model.tokens = phone(hub.model.tokens.clone(), 1.0);
    let mut desk = Desk::sized((393.0, 700.0), |hub| {
        listed(hub);
        small(hub);
    })?;
    let rows = ["search-0.replace", "search-0.in", "search-0.skip"];
    assert!(rows.iter().all(|key| desk.rect(key).is_none()));
    desk.tap("search-0.more")?;
    assert!(rows.iter().all(|key| desk.rect(key).is_some()));
    let filled = Desk::sized((393.0, 700.0), |hub| {
        chosen(hub);
        small(hub);
    })?;
    assert!(rows.iter().all(|key| filled.rect(key).is_some()));
    // The one field filled is emptied: it goes from under no finger.
    let mut desk = Desk::sized((393.0, 700.0), |hub| {
        listed(hub);
        small(hub);
        let include = "s".to_owned();
        told(
            hub,
            SearchAct::Want(Query {
                include,
                ..Query::default()
            }),
        );
    })?;
    desk.tap("search-0.in")?;
    press(&mut desk.rt, Key::End, false);
    press(&mut desk.rt, Key::Backspace, false);
    desk.pass(300)?;
    assert_eq!(desk.field(IN), "");
    assert!(rows.iter().all(|key| desk.rect(key).is_some()));
    Ok(())
}

#[test]
fn the_tab_says_what_was_found_and_how_long_it_took() -> Check {
    let mut hub = Hub::new(DEFS, Vec::new());
    let hub = Rc::get_mut(&mut hub).ok_or("shared")?.get_mut();
    chosen(hub);
    let id = ThreadId::new(THREAD);
    let finder = hub.model.wire.searches.get(&id).ok_or("no search")?;
    assert_eq!(meta(finder), "6 matches in 4 files · 0.04 s");
    let mut blank = asked();
    blank.query.clear();
    told(hub, SearchAct::Want(blank));
    let finder = hub.model.wire.searches.get(&id).ok_or("no search")?;
    assert_eq!(meta(finder), "");
    let picked = hub.panes.get::<State>(Some(SCENE_PANE));
    assert!(picked.is_some_and(|state| state.picked.is_some()));
    Ok(())
}
