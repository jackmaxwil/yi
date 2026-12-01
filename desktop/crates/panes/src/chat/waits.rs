//! A step about a background job: its row says what is waited on and how it stands, and the
//! measure under it says when.

use rune::{El, Icon, Span, col, el, rich, row, text};
use yd_core::ids::Millis;
use yd_core::reduce::jobs::{JobCall, Standing};
use yd_core::reduce::turns::ToolCall;
use yd_core::tokens::{Rgba, Tokens};
use yd_ui::kit::icons::glyph;
use yd_ui::line_icon;
use yd_ui::theme::look::{BODY, CODE_LINE, LABEL, META, colour};
use yd_ui::theme::scale::METER_TRACK;

use crate::chat::messages::line;

pub(crate) static CLOCK: Icon = line_icon!(
    "clock",
    r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#
);

/// Lines of what a job printed that its arrival shows; the rest is the model's to read.
const TAIL: usize = 4;

/// `m:ss`, as the chat writes a wait.
pub(crate) fn clock(ms: u64) -> String {
    let secs = ms / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// The one colour a job's row wears, by how the job stands.
pub(crate) fn tone(tokens: &Tokens, standing: Standing) -> Rgba {
    match standing {
        Standing::Waiting | Standing::Background | Standing::Running => tokens.accent,
        Standing::Exited(0) => tokens.ok,
        Standing::Exited(_) | Standing::Killed => tokens.bad,
        Standing::Stopped => tokens.warn,
    }
}

/// What the call did about its job, as the row's verb.
pub(crate) fn verb(standing: Standing) -> &'static str {
    match standing {
        Standing::Background => "Started",
        Standing::Waiting => "Waiting",
        Standing::Running => "Waited",
        Standing::Exited(_) | Standing::Killed => "Ran",
        Standing::Stopped => "Stopped",
    }
}

/// How long `call` has run: the server's measure once it answered, the clock until then.
pub(crate) fn elapsed(call: &ToolCall, now: Millis) -> u64 {
    let running = || Some(now.0.saturating_sub(call.started?.0));
    call.duration()
        .map(|took| took.0)
        .or_else(running)
        .unwrap_or(0)
}

/// `words` with the stretch from `at` of `len` bytes in the job's tone.
fn toned(tokens: &Tokens, job: &JobCall, words: String, at: usize, len: usize) -> El {
    let span = Span::new(at, at.saturating_add(len)).color(colour(tone(tokens, job.standing)));
    rich(words, vec![span]).color(colour(tokens.faint))
}

/// The row's last words: `job 26 · exit 1`, the standing in its tone.
pub(crate) fn result(tokens: &Tokens, job: &JobCall, elapsed: u64) -> El {
    let lead = job
        .job
        .map(|job| format!("job {job} · "))
        .unwrap_or_default();
    let stands = match (job.standing, job.asked) {
        (Standing::Waiting, Some(asked)) => format!("{} of {}", clock(elapsed), clock(asked)),
        (standing, _) => standing.word(),
    };
    let own = if job.arrived { " · on its own" } else { "" };
    let words = format!("{lead}{stands}{own}");
    toned(tokens, job, words, lead.len(), stands.len()).font(LABEL)
}

/// A measure of `done` in `total`: a line, a bead where it stands, and the track left.
fn bar(tokens: &Tokens, ink: Rgba, done: u64, total: u64) -> El {
    let share = match total {
        0 => 0.0,
        total => done.min(total) as f32 / total as f32,
    };
    row()
        .w_full()
        .h(6.0)
        .center_y()
        .child(el().grow(share.max(0.001)).h(2.0).fill(colour(ink)))
        .child(el().size(6.0, 6.0).radius(3.0).fill(colour(ink)))
        .child(
            el().grow((1.0 - share).max(0.001))
                .h(2.0)
                .fill(colour(METER_TRACK.of(tokens))),
        )
}

/// Under the row: the wait as a bar and, once something happened, when and what.
pub(crate) fn measure(tokens: &Tokens, key: &str, job: &JobCall, elapsed: u64) -> Option<El> {
    let word = job.standing.word();
    let (done, total, at, said) = match (job.standing, job.became, job.asked) {
        (Standing::Background, Some((after, limit)), _) => {
            let said = format!("became a job · limit {}", clock(limit));
            (after, limit, after, Some((0, said)))
        }
        (Standing::Waiting, _, Some(asked)) => (elapsed, asked, elapsed, None),
        (standing, _, Some(asked)) if elapsed > 0 => {
            let (how, end) = match standing {
                Standing::Running => ("when", "ran out"),
                _ => ("while", "was open"),
            };
            let said = format!("{word} {how} a wait of {} {end}", clock(asked));
            (elapsed, asked, elapsed, Some((word.len(), said)))
        }
        _ => return None,
    };
    let told = said.map(|(toned_len, said)| {
        let when = format!("{} ", clock(at));
        let words = format!("{when}{said}");
        toned(tokens, job, words, when.len(), toned_len).font(META)
    });
    Some(
        col()
            .key(format!("{key}.measure"))
            .w_full()
            .pl(19.0)
            .pb(2.0)
            .gap(2.0)
            .child(bar(tokens, tone(tokens, job.standing), done, total))
            .children(told),
    )
}

/// A job's result that came on its own: the row a wait on it would have left, and the last
/// lines it printed.
pub(crate) fn arrived(tokens: &Tokens, key: &str, job: &JobCall, printed: &str) -> El {
    let lines: Vec<&str> = printed.lines().collect();
    let tail = lines
        .get(lines.len().saturating_sub(TAIL)..)
        .unwrap_or_default();
    let head = row()
        .w_full()
        .h(20.0)
        .gap(6.0)
        .center_y()
        .child(glyph(&CLOCK, 13.0, tone(tokens, job.standing)))
        .child(
            text(verb(job.standing))
                .font(BODY)
                .color(colour(tokens.fg))
                .min_w(50.0),
        )
        .child(
            text(line(&job.command, 200))
                .font(CODE_LINE)
                .color(colour(tokens.dim))
                .truncate()
                .grow(1.0)
                .min_w(60.0),
        )
        .child(result(tokens, job, 0));
    let said = tail.iter().map(|said| {
        text(line(said, 200))
            .font(CODE_LINE)
            .color(colour(tokens.faint))
            .truncate()
    });
    col()
        .key(key.to_owned())
        .label(format!("Job {}", line(&job.command, 80)))
        .w_full()
        .child(head)
        .child(col().w_full().pl(19.0).children(said))
}
