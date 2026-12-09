//! One live page in a pane: an html or svg body written as a page file, run by the `browser`
//! source on a feed of its own, and drawn to a screen the pane keeps.

use rune::{El, Tx, col};
use yd_core::command::{table::Run, tools::web};
use yd_core::feed::SourceCmd;
use yd_core::ids::{FeedId, PaneId};
use yd_core::msg::Msg;
use yd_core::reduce::turns::Transcript;
use yd_ui::screen::input::Input;
use yd_ui::screen::surface::{Screen, surface};
use yd_ui::win::{Win, dispatch};

/// The page engine's helpers: Yi's browser crate where a page can be run, else none, so a
/// fence shows its source and a picture opens nothing (an iPhone app starts no process).
#[cfg(feature = "pages")]
pub(crate) use yi_browser as browser;
#[cfg(not(feature = "pages"))]
pub(crate) mod browser {
    use std::io;
    use std::path::PathBuf;

    pub const MAX_FENCE: usize = 0;

    pub fn visual_fences(_: &str) -> Vec<(&'static str, String)> {
        Vec::new()
    }

    pub fn page_html(_: &str, _: &str) -> String {
        String::new()
    }

    pub fn picture_page(_: &str, _: &str) -> String {
        String::new()
    }

    pub fn page_file(_: &str) -> io::Result<PathBuf> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// Messages from the end a chat looks back through for the newest visual fence.
const LOOK_BACK: usize = 20;

/// What a pane keeps for its page: the screen the source draws to, the page last asked for,
/// and the size last told; `at` names the pane, or none for the window's one chat page.
#[derive(Debug, Default)]
pub struct Page {
    pub screen: Screen,
    opened: Option<String>,
    told: Option<(u16, u16)>,
}

fn with(win: &mut Win, at: Option<PaneId>, edit: impl FnOnce(&mut Page)) {
    if let Ok(mut hub) = win.hub.try_borrow_mut()
        && let Some(page) = hub.panes.get_mut::<Page>(at)
    {
        edit(page);
    }
}

/// Asks the source for the body's page unless it is the one last asked.
fn show(win: &mut Win, at: Option<PaneId>, feed: FeedId, mime: &str, body: &str) {
    let Ok(file) = browser::page_file(&browser::page_html(mime, body)) else {
        return;
    };
    let url = format!("file://{}", file.display());
    let mut fresh = false;
    with(win, at, |page| {
        fresh = page.opened.as_deref() != Some(url.as_str());
        page.opened = Some(url.clone());
    });
    if fresh {
        let mut run = Run::new(web::OPEN);
        run.text = Some(url);
        dispatch(win, Msg::Source(feed, SourceCmd::Run(run)));
    }
}

/// The surface's input: its size once per change, the rest as typed.
fn send(win: &mut Win, at: Option<PaneId>, feed: FeedId, input: Input) {
    let ask = match input {
        Input::Resized { width, height } => {
            let side = |v: u32| u16::try_from(v).unwrap_or(u16::MAX).max(1);
            let size = (side(width), side(height));
            let mut fresh = false;
            with(win, at, |page| {
                fresh = page.told != Some(size);
                page.told = Some(size);
            });
            if !fresh {
                return;
            }
            SourceCmd::Resize {
                cols: size.0,
                rows: size.1,
            }
        }
        other => match other.ask() {
            Some(input) => SourceCmd::Screen(input),
            None => return,
        },
    };
    dispatch(win, Msg::Source(feed, ask));
}

/// The page `height` points tall, opened once laid out; presses and keys on it reach the page.
pub fn view(
    key: &str,
    at: Option<PaneId>,
    feed: FeedId,
    screen: &Screen,
    (mime, body): (&str, &str),
    height: f32,
) -> El {
    let (mime, body) = (mime.to_owned(), body.to_owned());
    let on = move |win: &mut Win, input| send(win, at, feed, input);
    col()
        .key(key.to_owned())
        .w_full()
        .h(height)
        .on_layout_tx(move |win: &mut Win, _: [f32; 4], _: &mut Tx| {
            show(win, at, feed, &mime, &body);
        })
        .child(surface(&format!("{key}.page"), screen, on))
}

/// The newest html or svg fence among the last answers: the message's index, kind and body.
pub fn newest_fence(transcript: &Transcript) -> Option<(usize, &'static str, String)> {
    let mut messages = transcript.messages.iter().enumerate().rev().take(LOOK_BACK);
    messages.find_map(|(at, message)| {
        let said = message.said().filter(|said| !said.user)?;
        let fences = said.blocks.iter().rev().find_map(|block| match block {
            yd_core::reduce::said::Block::Text(words) => browser::visual_fences(words).pop(),
            _ => None,
        });
        let (mime, body) = fences?;
        (body.chars().count() <= browser::MAX_FENCE).then_some((at, mime, body))
    })
}
