//! The card `/quota` opens over the box: how much of each subscription's limits is used, and when
//! each starts over.

use rune::{El, ScrollSpec, TextStyle, Tx, col, row, text};
use yd_core::command::table::Route;
use yd_core::ids::{CommandId, PaneId};
use yd_core::msg::Msg;
use yd_core::reduce::state::{Limits, Read};
use yd_core::reduce::step::commands::{LIMITS_ASK, LIMITS_CLOSE};
use yd_core::reduce::threads::Thread;
use yd_core::tokens::Tokens;
use yd_core::wire::frame::Frame;
use yd_core::wire::request::{AcpQuota, AcpQuotaGroup, AcpQuotaWindow};
use yd_ui::kit::meter::meter;
use yd_ui::pane::PaneCx;
use yd_ui::theme::look::{BODY, META, colour};
use yd_ui::theme::scale::{HIT, SEMIBOLD};
use yd_ui::win::{Win, dispatch};

use super::back::press;

/// Every login's limits together may be long: past this the card scrolls.
const TALL: f32 = 260.0;

fn tell(win: &mut Win, pane: PaneId, command: CommandId, words: &str) {
    if let Some(run) = super::thread_run(win, pane, command, Some(words.to_owned())) {
        dispatch(win, Msg::Command(Route::Wire, run));
    }
}

/// Asks for the limits of `of`: nothing for the session's own provider, `all` for every login.
pub(super) fn open(win: &mut Win, pane: PaneId, of: &str) {
    tell(win, pane, LIMITS_ASK, of.trim());
}

/// The card in `thread`, while its limits are shown.
pub(crate) fn standing<'a>(pane: &PaneCx<'a>, thread: Option<&Thread>) -> Option<&'a Limits> {
    let limits = pane.hub.model.wire.limits.as_ref()?;
    (limits.thread == thread?.id).then_some(limits)
}

fn limit(tokens: &Tokens, key: &str, limit: &AcpQuotaWindow) -> El {
    let used = limit.used.as_f64().unwrap_or_default() as f32;
    let said = |words: String, ink| text(words).font(META).color(colour(ink));
    let resets = limit.resets.as_ref().map(|at| format!("resets {at}"));
    let bar = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(said(limit.label.clone(), tokens.fg).w(110.0).truncate())
        .child(meter(tokens, &format!("{key}.used"), used))
        .child(said(format!("{} used", limit.percent), tokens.fg));
    col()
        .key(key.to_owned())
        .w_full()
        .child(bar)
        .children(resets.map(|at| said(at, tokens.dim).wrap()))
}

fn group(tokens: &Tokens, key: &str, group: &AcpQuotaGroup) -> El {
    let named = text(group.name.clone()).font(META).color(colour(tokens.fg));
    let serves = group.models.clone().map(|models| {
        let models = text(models).font(META).color(colour(tokens.dim));
        models.wrap()
    });
    let rows = group.windows.iter().enumerate();
    let rows = rows.map(|(n, one)| limit(tokens, &format!("{key}.{n}"), one));
    let rows: Vec<El> = rows.collect();
    col()
        .w_full()
        .gap(5.0)
        .child(named)
        .children(serves)
        .children(rows)
}

fn section(tokens: &Tokens, key: &str, of: &AcpQuota) -> El {
    let key = format!("{key}.{}", of.provider);
    let more = [&of.plan, &of.project].into_iter().flatten();
    let title = more.fold(of.provider.clone(), |title, part| {
        format!("{title} · {part}")
    });
    let line = |words: &String, ink| text(words.clone()).font(META).color(colour(ink)).wrap();
    let groups = of.groups.iter().enumerate();
    let groups = groups.map(|(n, one)| group(tokens, &format!("{key}.{n}"), one));
    let groups: Vec<El> = groups.collect();
    col()
        .key(key.clone())
        .w_full()
        .gap(6.0)
        .child(text(title).font(META).color(colour(tokens.accent)).wrap())
        .children(of.error.as_ref().map(|why| line(why, tokens.need)))
        .children(groups)
        .children(of.note.as_ref().map(|note| line(note, tokens.dim)))
}

pub(super) fn card(tokens: &Tokens, key: &str, pane: PaneId, limits: &Limits) -> El {
    let key = format!("{key}.composer.limits");
    let bold = TextStyle {
        weight: SEMIBOLD,
        ..BODY
    };
    let line = |words: String, ink| {
        let line = text(words).key(format!("{key}.said")).font(META);
        line.color(colour(ink)).wrap()
    };
    let body = match &limits.read {
        Read::Asked => line("Reading…".to_owned(), tokens.dim),
        Read::Refused(why) => line(why.clone(), tokens.need),
        Read::Said(sections) if sections.is_empty() => {
            line("No limits to show".to_owned(), tokens.dim)
        }
        Read::Said(sections) => {
            let sections: Vec<El> = (sections.iter())
                .map(|one| section(tokens, &key, one))
                .collect();
            col()
                .key(format!("{key}.list"))
                .w_full()
                .max_h(TALL)
                .gap(10.0)
                .children(sections)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
        }
    };
    let act = |part: &str, words: &'static str, command: CommandId, with: String| {
        press(tokens, format!("{key}.{part}"), words)
            .min_h(HIT.of(tokens))
            .on_press(move |win: &mut Win, _: &mut Tx| tell(win, pane, command, &with))
    };
    let all = (limits.of != "all").then(|| act("all", "Every login", LIMITS_ASK, "all".to_owned()));
    let again = act("again", "Read again", LIMITS_ASK, limits.of.clone());
    let buttons = row()
        .gap(16.0)
        .center_y()
        .child(again)
        .children(all)
        .child(act("close", "Close", LIMITS_CLOSE, String::new()));
    col()
        .key(key.clone())
        .w_full()
        .px(10.0)
        .py(10.0)
        .gap(6.0)
        .radius(8.0)
        .fill(colour(tokens.raised))
        .child(text("Usage limits").font(bold).color(colour(tokens.fg)))
        .child(body)
        .child(buttons)
}

/// The mockup's chat over the reply a real server gave for a Kimi login.
pub(crate) fn scene(hub: &mut yd_ui::win::Hub) {
    const REPLIES: &str =
        include_str!("../../../../../../crates/types/tests/fixtures/acp/methods/quota-v1.jsonl");
    crate::chat::pane::scenes::mockup(hub);
    let wire = &mut hub.model.wire;
    let reply = Frame::decode(REPLIES.lines().last().unwrap_or_default().as_bytes());
    let thread = wire.threads.keys().next().cloned();
    if let (
        Ok(Frame::Reply {
            result: Ok(said), ..
        }),
        Some(thread),
    ) = (reply, thread)
    {
        let (of, read) = (String::new(), Read::of(said));
        wire.limits = Some(Limits { thread, of, read });
    }
}
