//! The message box keeps its place while other things come and go around it.

use std::error::Error;

use rune::Runtime;
use yd_core::ids::Millis;
use yd_core::reduce::state::Link;
use yd_core::wire::event::Down;
use yd_ui::pane::SCENE_PANE;
use yd_ui::theme::scale::{HIT, phone};
use yd_ui::win::{Hub, Win};

use super::super::scenes;
use super::{draw, press};
use crate::chat::composer::Unattached;

type Check = Result<(), Box<dyn Error>>;

const BOX: &str = "chat-0.composer";

/// Frames `rt` for half a second; the box must be one box, with its left and bottom edges still.
fn still(rt: &mut Runtime<Win>, what: &str) -> Check {
    let boxes = |rt: &Runtime<Win>| {
        let tree = rt.elements();
        let of = tree.iter().filter(|e| e.key.as_deref() == Some(BOX));
        of.map(|e| [e.rect[0], e.rect[1] + e.rect[3]])
            .collect::<Vec<_>>()
    };
    let rest = boxes(rt);
    assert_eq!(rest.len(), 1, "{what}: {rest:?} at rest");
    for frame in 0..30 {
        rt.frame(1.0 / 60.0);
        let now = boxes(rt);
        let moved =
            |(a, b): (&[f32; 2], &[f32; 2])| (a[0] - b[0]).abs().max((a[1] - b[1]).abs()) > 0.5;
        assert!(
            now.len() == 1 && !now.iter().zip(&rest).any(moved),
            "{what}, frame {frame}: {now:?}, {rest:?} at rest"
        );
    }
    Ok(())
}

fn settle(rt: &mut Runtime<Win>) {
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
}

/// Dies with the way back to the newest line a row over the box, or the box with no key: the
/// button went at the tail, and the box flew in from the button's place over its own ghost.
#[test]
fn the_box_stays_put_as_the_reader_leaves_the_newest_line_and_comes_back() -> Check {
    let finger: fn(&mut Hub) = |hub| {
        scenes::long(hub, 60);
        hub.model.tokens = phone(hub.model.tokens.clone(), 1.35);
        assert!(HIT.of(&hub.model.tokens) > 0.0);
    };
    for (setup, size) in [
        (
            (|hub| scenes::long(hub, 60)) as fn(&mut Hub),
            (900.0, 800.0),
        ),
        (finger, (390.0, 700.0)),
    ] {
        let mut rt = draw(setup, size)?;
        settle(&mut rt);
        rt.wheel_xy(200.0, 200.0, 0.0, 900.0);
        still(&mut rt, "scrolled up")?;
        settle(&mut rt);
        rt.wheel_xy(200.0, 200.0, 0.0, -3_000.0);
        still(&mut rt, "scrolled down")?;
        rt.wheel_xy(200.0, 200.0, 0.0, 900.0);
        settle(&mut rt);
        press(&mut rt, "chat-0.jump")?;
        still(&mut rt, "pressed the way back")?;
    }
    Ok(())
}

/// Dies with the box known by its place among the lines over it: one that came or went made it
/// fly in from there.
#[test]
fn the_box_stays_put_as_lines_come_and_go_over_it() -> Check {
    let mut rt = draw(|hub| scenes::long(hub, 6), (900.0, 800.0))?;
    settle(&mut rt);
    type Change = fn(&mut Hub, bool);
    let note: Change = |hub, on| {
        if let Some(kept) = hub.panes.get_mut::<Unattached>(Some(SCENE_PANE)) {
            kept.0 = on.then(|| "The picture is too large".to_owned());
        }
    };
    let lost: Change = |hub, on| {
        let since = Millis(0);
        hub.model.wire.link = match on {
            true => Link::Down {
                why: Down::NoServer,
                since,
            },
            false => Link::Up {
                server: String::new(),
                since,
                latency: None,
            },
        };
    };
    for (change, line) in [(note, "a note"), (lost, "the server's bar")] {
        for on in [true, false] {
            let before = super::texts(&rt.elements());
            rt.update(move |win: &mut Win, _| {
                if let Ok(mut hub) = win.hub.try_borrow_mut() {
                    change(&mut hub, on);
                }
            });
            still(&mut rt, &format!("{line}: {on}"))?;
            assert_ne!(before, super::texts(&rt.elements()), "{line}: {on}");
        }
    }
    Ok(())
}
