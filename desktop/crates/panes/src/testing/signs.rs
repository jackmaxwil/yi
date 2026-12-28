//! The sign beside each test in an open file: how it stood last, and a press that runs it.

use std::cell::RefCell;
use std::rc::Rc;

use rune::El;
use yd_core::ids::{PaneId, ThreadId};
use yd_core::msg::Msg;
use yd_core::reduce::benches::{
    Bench, Found, Mark, TestsAct, TestsAsk, TestsOf, may_test, outline,
};
use yd_ui::pane::PaneCx;
use yd_ui::shown;
use yd_ui::win::{Hub, Win, dispatch};

use crate::code_view::edit::{Editor, id_of, with};

/// The text the tests were read from: the file as it was read, or a draft by its stamp and
/// whether it is unsaved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Text {
    Disk(u64),
    Draft(u64, bool),
}

impl Text {
    fn unsaved(self) -> bool {
        matches!(self, Text::Draft(_, true))
    }
}

/// The tests of the text a pane showed last, read again once it moves, and their states as the
/// session's list had them at that stamp.
#[derive(Default)]
pub(crate) struct Signs(RefCell<Option<Kept>>);

struct Kept {
    path: String,
    at: Text,
    found: Vec<Found>,
    of: (ThreadId, u64),
    marks: Rc<Vec<Mark>>,
}

/// The file `pane` shows by its place in the folder its session works in, where the tests are:
/// none for a file of the project folder while the session has a checkout of its own.
fn path_of(hub: &Hub, pane: PaneId) -> Option<String> {
    let id = id_of(hub, pane)?;
    let folder = shown::works_in(hub, shown::of_pane(hub, pane)?);
    let path = id.path.strip_prefix(folder)?.strip_prefix('/')?;
    may_test(path).then(|| path.to_owned())
}

/// Each test in `text` with how it stood last.
pub(crate) fn marks(hub: &Hub, pane: PaneId, signs: &Signs, at: Text, text: &str) -> Rc<Vec<Mark>> {
    let read = || {
        let (path, thread) = (path_of(hub, pane)?, &shown::of_pane(hub, pane)?.id);
        let bench = hub.model.wire.benches.get(thread);
        let of = (thread.clone(), bench.map_or(0, Bench::stamp));
        let mut kept = signs.0.try_borrow_mut().ok()?;
        let same = (kept.as_ref()).is_some_and(|kept| kept.path == path && kept.at == at);
        if let Some(kept) = kept.as_ref().filter(|kept| same && kept.of == of) {
            return Some(kept.marks.clone());
        }
        let found = match kept.take().filter(|_| same) {
            Some(kept) => kept.found,
            None => outline(&path, text),
        };
        let blank = Bench::default();
        let marks = bench
            .unwrap_or(&blank)
            .marks(&path, found.clone(), at.unsaved());
        let marks = Rc::new(marks);
        *kept = Some(Kept {
            path,
            at,
            found,
            of,
            marks: marks.clone(),
        });
        Some(marks)
    };
    read().unwrap_or_default()
}

/// Why the tests of the shown file have no result: the last press here was refused, or their run
/// came to nothing.
pub(crate) fn unmade(pane: &PaneCx<'_>) -> Option<String> {
    let path = path_of(pane.hub, pane.pane)?;
    let thread = shown::of_pane(pane.hub, pane.pane)?;
    let bench = pane.hub.model.wire.benches.get(&thread.id)?;
    let pressed = pane.state::<Editor>()?.pressed.as_ref() == Some(&path);
    let refused = bench.said().filter(|_| pressed).map(str::to_owned);
    refused.or_else(|| bench.unmade(&path))
}

/// Asks how the tests of the shown file stand, the first time a file that may have some shows.
pub(crate) fn asked(pane: &PaneCx<'_>, key: &str) -> Option<El> {
    path_of(pane.hub, pane.pane)?;
    let thread = shown::of_pane(pane.hub, pane.pane)?;
    Some(super::pane::wanted(key, &thread.id))
}

/// Runs the test `name` of the file `pane` shows.
pub(crate) fn press(win: &mut Win, pane: PaneId, name: &str) {
    let read = win.hub.try_borrow().ok().and_then(|hub| {
        let thread = shown::of_pane(&hub, pane)?.id.clone();
        Some((thread, path_of(&hub, pane)?))
    });
    if let Some((thread, path)) = read {
        with(win, pane, |editor| editor.pressed = Some(path.clone()));
        let name = name.to_owned();
        let run = TestsAsk::Run(TestsOf::One { path, name });
        dispatch(win, Msg::Tests(thread, TestsAct::Press(run)));
    }
}
