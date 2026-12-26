//! The card `/watch` opens over the box: the commands Yi runs again and again until what they
//! wait for is there, each with a check made now and a stop that asks once.

use rune::{El, ScrollSpec, TextStyle, Tx, col, row, text};
use yd_core::command::table::Route;
use yd_core::ids::{CommandId, Millis, PaneId};
use yd_core::msg::Msg;
use yd_core::reduce::state::Watching;
use yd_core::reduce::step::commands::{WATCH_CHECK, WATCH_CLOSE, WATCH_LIST, WATCH_STOP};
use yd_core::reduce::threads::Thread;
use yd_core::tokens::Tokens;
use yd_core::wire::frame::Frame;
use yd_core::wire::request::{Job, JobStatus, WatcherTrigger};

use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::theme::scale::{HIT, SEMIBOLD};
use yd_ui::win::{Win, dispatch};

use super::back::press;
use crate::chat_doc::view::ago;

/// A session may keep many: past this the card scrolls.
const TALL: f32 = 260.0;

/// `with` is the watcher's id, empty for the card's own buttons.
fn tell(win: &mut Win, pane: PaneId, command: CommandId, with: &str) {
    if let Some(run) = super::thread_run(win, pane, command, Some(with.to_owned())) {
        dispatch(win, Msg::Command(Route::Wire, run));
    }
}

pub(super) fn open(win: &mut Win, pane: PaneId) {
    tell(win, pane, WATCH_LIST, "");
}

/// The watchers `thread` shows, and the time now.
pub(crate) fn standing<'a>(
    pane: &PaneCx<'a>,
    thread: Option<&Thread>,
) -> Option<(&'a Watching, Millis)> {
    let shown = pane.hub.model.wire.watching.as_ref()?;
    (shown.thread == thread?.id).then_some((shown, pane.hub.model.now))
}

/// How a watcher stands in the terminal's own words, and whether it still runs.
fn state(job: &Job) -> (String, bool) {
    let trigger = job.watcher.as_ref().and_then(|w| w.triggered.as_ref());
    match &job.status {
        JobStatus::Active => (job.schedule.expression.clone(), true),
        JobStatus::Paused => (format!("{}, paused", job.schedule.expression), true),
        JobStatus::Completed => (
            trigger
                .map_or("completed", WatcherTrigger::as_str)
                .replace('_', " "),
            false,
        ),
        JobStatus::Cancelled => ("stopped".to_owned(), false),
        JobStatus::Other(other) => (other.clone(), false),
    }
}

fn watcher(tokens: &Tokens, key: &str, pane: PaneId, job: &Job, sure: bool, now: Millis) -> El {
    let key = format!("{key}.{}", job.id);
    let line = |words: String, ink| text(words).font(META).color(colour(ink)).wrap();
    let probe = job.watcher.as_ref().map(|w| w.spec.probe.as_str());
    // Yi's own words for a watcher nobody named say nothing.
    let name = match probe {
        Some(probe) if job.prompt == "watch job" => probe,
        _ => &job.prompt,
    };
    let (stands, runs) = state(job);
    let seen = job.watcher.as_ref().map(|w| match w.last_probe_at {
        Some(at) => format!("checked {}", ago(Millis(at), now)),
        None => "not checked yet".to_owned(),
    });
    let saw = job.watcher.as_ref().and_then(|w| w.last_progress.clone());
    let facts: Vec<String> = [Some(stands), seen, saw].into_iter().flatten().collect();
    let error = job.watcher.as_ref().and_then(|w| w.last_error.clone());
    let act = |part: &str, words: &'static str, command: CommandId| {
        let id = job.id.clone();
        press(tokens, format!("{key}.{part}"), words)
            .min_h(HIT.of(tokens))
            .on_press(move |win: &mut Win, _: &mut Tx| tell(win, pane, command, &id))
    };
    let stop = if sure { "Confirm stop" } else { "Stop" };
    let acts = runs.then(|| {
        row()
            .gap(16.0)
            .center_y()
            .child(act("check", "Check now", WATCH_CHECK))
            .child(act("stop", stop, WATCH_STOP))
    });
    col()
        .key(key.clone())
        .w_full()
        .gap(2.0)
        .child(line(name.to_owned(), tokens.fg))
        .child(line(facts.join(" · "), tokens.dim))
        .children(error.map(|why| line(why, tokens.need)))
        .children(acts)
}

pub(super) fn card(tokens: &Tokens, key: &str, pane: PaneId, shown: &Watching, now: Millis) -> El {
    let key = format!("{key}.composer.watching");
    let bold = TextStyle {
        weight: SEMIBOLD,
        ..BODY
    };
    let line = |part: &str, words: String, ink| {
        let line = text(words).key(format!("{key}.{part}")).font(META);
        line.color(colour(ink)).wrap()
    };
    let body = match &shown.jobs {
        None if shown.said.is_some() => None,
        None => Some(line("reading", "Reading…".to_owned(), tokens.dim)),
        Some(jobs) if jobs.is_empty() => {
            let none = "No watchers. Ask Yi to watch for something, such as the end of a build.";
            Some(line("none", none.to_owned(), tokens.dim))
        }
        Some(jobs) => {
            let rows = jobs.iter().map(|job| {
                let sure = shown.sure.as_ref() == Some(&job.id);
                watcher(tokens, &key, pane, job, sure, now)
            });
            let rows: Vec<El> = rows.collect();
            Some(
                col()
                    .key(format!("{key}.list"))
                    .w_full()
                    .max_h(TALL)
                    .gap(10.0)
                    .children(rows)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    }),
            )
        }
    };
    let act = |part: &str, words: &'static str, command: CommandId| {
        press(tokens, format!("{key}.{part}"), words)
            .min_h(HIT.of(tokens))
            .on_press(move |win: &mut Win, _: &mut Tx| tell(win, pane, command, ""))
    };
    let said = shown.said.clone();
    col()
        .key(key.clone())
        .w_full()
        .px(10.0)
        .py(10.0)
        .gap(6.0)
        .radius(8.0)
        .fill(colour(tokens.raised))
        .child(text("Watching").font(bold).color(colour(tokens.fg)))
        .children(said.map(|why| line("said", why, tokens.need)))
        .children(body)
        .child(
            row()
                .gap(16.0)
                .center_y()
                .child(act("again", "Read again", WATCH_LIST))
                .child(act("close", "Close", WATCH_CLOSE)),
        )
}

/// The mockup's chat over the two watchers a real server listed, with one Stop pressed once.
pub(crate) fn scene(hub: &mut yd_ui::win::Hub) {
    const REPLIES: &str =
        include_str!("../../../../../../crates/types/tests/fixtures/acp/host/watch-v1.jsonl");
    crate::chat::pane::scenes::mockup(hub);
    let wire = &mut hub.model.wire;
    // The list after the check; the last one has a stopped watcher.
    let reply = REPLIES.lines().nth(9).unwrap_or_default();
    let reply = Frame::decode(reply.as_bytes());
    let thread = wire.threads.keys().next().cloned();
    if let (
        Ok(Frame::Reply {
            result: Ok(said), ..
        }),
        Some(thread),
    ) = (reply, thread)
    {
        let jobs = Watching::read(said).ok();
        let sure = jobs
            .as_ref()
            .and_then(|jobs| jobs.last())
            .map(|job| job.id.clone());
        let said = None;
        wire.watching = Some(Watching {
            thread,
            jobs,
            sure,
            said,
        });
    }
}
