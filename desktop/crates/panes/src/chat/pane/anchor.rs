//! Where the reader of a conversation is, kept as the row at its top: a window crossing the
//! grid's floor rewraps every row above that one, so an offset in points shows another row.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use rune::{El, Tx};
use yd_ui::win::Win;

/// One conversation's anchor, shared by the handlers of its rows.
// ponytail: an unkeyed or undrawn row leaves the offset in points; key such rows if one misleads.
#[derive(Debug, Default, Clone)]
pub struct Anchor(Rc<Kept>);

#[derive(Debug, Default)]
struct Kept {
    /// The conversation's top in view points, as last laid out.
    top: Cell<f32>,
    /// The view's zoom, so a row's place is kept in the glass's points.
    zoom: Cell<f32>,
    /// Counts the layouts that moved the timeline: rows reported in one are compared.
    pass: Cell<u32>,
    /// The smallest row spanning the top in the newest layout that drew one.
    row: RefCell<Option<Mark>>,
    /// From a redraw from nothing until the reader scrolls: the layouts between are not theirs.
    held: Cell<bool>,
}

#[derive(Debug, Clone)]
struct Mark {
    /// None for an unkeyed row: nothing to scroll back to.
    key: Option<String>,
    /// Its top less the view's, in the glass's points.
    at: f32,
    height: f32,
    pass: u32,
}

impl Anchor {
    /// The conversation is drawn again from nothing: the layouts it causes keep the row.
    pub(crate) fn rewind(&self) {
        self.0.held.set(true);
    }

    /// The reader scrolled: where they are now is theirs.
    pub(crate) fn read(&self) {
        self.0.held.set(false);
    }

    /// The conversation laid out at `top`, in a view zoomed `zoom`.
    pub(crate) fn place(&self, top: f32, zoom: f32) {
        self.0.top.set(top);
        self.0.zoom.set(zoom.max(1.0));
    }

    /// Watches the timeline: each layout that moves it starts a pass.
    pub(crate) fn timeline(&self, timeline: El) -> El {
        let kept = Rc::clone(&self.0);
        timeline.chain_on_layout_tx(move |_: &mut Win, _, tx: &mut Tx| {
            tx.live_only();
            kept.pass.set(kept.pass.get().wrapping_add(1));
        })
    }

    /// Asks for the kept row at its kept place, after the jump to the offset in points.
    pub(crate) fn restore(&self, tx: &mut Tx) {
        let mark = self.0.row.borrow().clone();
        if let Some(Mark {
            key: Some(key), at, ..
        }) = mark
        {
            tx.scroll_key_to(key, at / self.0.zoom.get().max(1.0));
        }
    }

    /// Watches `row`, which scrolls back by `key`: the smallest row spanning the top in a pass is
    /// where the reader is.
    pub(crate) fn row(&self, row: El, key: Option<String>) -> El {
        let kept = Rc::clone(&self.0);
        row.chain_on_layout_tx(move |_: &mut Win, [_, y, _, height], tx: &mut Tx| {
            tx.live_only();
            let (top, pass) = (kept.top.get(), kept.pass.get());
            if kept.held.get() || y > top || top >= y + height {
                return;
            }
            let mut kept_row = kept.row.borrow_mut();
            let finer = kept_row
                .as_ref()
                .is_none_or(|m| m.pass != pass || height < m.height);
            if finer {
                let at = (y - top) * kept.zoom.get().max(1.0);
                let key = key.clone();
                *kept_row = Some(Mark {
                    key,
                    at,
                    height,
                    pass,
                });
            }
        })
    }
}
