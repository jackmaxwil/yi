//! One live page in a pane: an html or svg body written as a page file, run by the `browser`
//! source on a feed of its own, and drawn to a screen the pane keeps.

use rune::{El, Tx, col};
use yd_core::command::{table::Run, tools::web};
use yd_core::feed::{CHAT_PAGE, NOTEBOOK, REMOTE, REPORT, SourceCmd, WEB};
use yd_core::ids::{FeedId, PaneId};
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::reduce::turns::Transcript;
use yd_ui::screen::input::Input;
use yd_ui::screen::surface::{Screen, surface};
use yd_ui::win::{Hub, Win, dispatch};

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

/// The screen the page of `feed` is drawn to: the first pane of the feed's kind has it, else
/// the window's one chat page. None for a feed that is no page, or with no such pane open.
pub fn screen_of(hub: &Hub, feed: FeedId) -> Option<Screen> {
    use crate::{remote, report, web};
    let kind = match feed {
        WEB => PaneKind::Web,
        REPORT => PaneKind::Report,
        REMOTE => PaneKind::Remote,
        NOTEBOOK => PaneKind::IPython,
        CHAT_PAGE => PaneKind::Chat,
        _ => return None,
    };
    // ponytail: one page a kind; a page a pane when two web panes are wanted at once.
    let panes = hub.model.grid.panes.iter();
    let ids = panes.filter(|pane| pane.kind == kind).map(|pane| pane.id);
    ids.chain([yd_ui::pane::SCENE_PANE]).find_map(|pane| {
        let pane = Some(pane);
        match kind {
            PaneKind::Report => Some(hub.panes.get::<report::pane::State>(pane)?.screen.clone()),
            PaneKind::Remote => Some(hub.panes.get::<remote::pane::State>(pane)?.screen.clone()),
            PaneKind::IPython => Some(hub.panes.get::<Page>(pane)?.screen.clone()),
            PaneKind::Chat => Some(hub.panes.get::<Page>(None)?.screen.clone()),
            _ => Some(hub.panes.get::<web::pane::State>(pane)?.screen.clone()),
        }
    })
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
    let Ok(file) = yi_browser::page_file(&yi_browser::page_html(mime, body)) else {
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
            yd_core::reduce::said::Block::Text(words) => yi_browser::visual_fences(words).pop(),
            _ => None,
        });
        let (mime, body) = fences?;
        (body.chars().count() <= yi_browser::MAX_FENCE).then_some((at, mime, body))
    })
}
