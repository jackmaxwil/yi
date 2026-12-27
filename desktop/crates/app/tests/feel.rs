//! How a long, real-shaped conversation feels: each test prints `feel <name> <p50> <p95> <max>`
//! in milliseconds a frame, read from Yi's frame spans. Release profile only, via `just feel`.

mod support;

use std::error::Error;
use std::time::Instant;

use rune::{Env, Key, KeyEvent, Mods, Runtime};
use support::long::{
    ANSWER, answers, feed, fresh, heavy_tool_lines, line, many_threads, tool_lines,
};
use support::scene::{WINDOW, frame, timed};
use yd_core::command::table::{FLIP_CHAT, Route, Run};
use yd_core::ids::CommandId;
use yd_core::msg::Msg;
use yd_core::pane::PaneKind;
use yd_core::spans::{CLICK_TO_OPEN, KEY_TO_SCREEN};
use yd_core::wire::replay::play_line;
use yd_ui::chrome::tabs::CLOSE;
use yd_ui::win::{Win, dispatch};
use yi_desktop::root;

type Check = Result<(), Box<dyn Error>>;

const FRAME: f64 = 1.0 / 120.0;
const PHONE: (f32, f32) = (390.0, 844.0);

fn window(lines: &str) -> Result<Runtime<Win>, Box<dyn Error>> {
    let win = fresh()?;
    let fold = Instant::now();
    feed(&win, lines)?;
    println!("\nfeel fold {:.3}", fold.elapsed().as_secs_f64() * 1000.0);
    let mut rt = Runtime::new(win, root::view, WINDOW, Env::new(true, 1.0));
    rt.poll = Some(root::poll);
    rt.on_key = Some(root::on_key);
    println!("\nfeel first_frame {:.3}", timed(&mut rt, FRAME));
    for _ in 0..30 {
        rt.frame(FRAME);
    }
    Ok(rt)
}

/// Prints the median, 95th percentile and worst of `frames`; the 95th percentile.
fn report(name: &str, mut frames: Vec<f64>) -> f64 {
    frames.sort_by(f64::total_cmp);
    let at = |q: usize| {
        let index = frames.len().saturating_mul(q) / 100;
        frames.get(index).copied().unwrap_or(0.0)
    };
    let max = frames.last().copied().unwrap_or(0.0);
    println!(
        "\nfeel {name} {:.3} {:.3} {max:.3} n={}",
        at(50),
        at(95),
        frames.len()
    );
    at(95)
}

/// Streams one long answer into the open thread, a small delta a frame.
fn stream_into(name: &str, rt: &mut Runtime<Win>, mut seq: usize, message: usize) -> f64 {
    let message = message.saturating_add(1);
    let mut start = Vec::new();
    for at in [17, 18] {
        seq = seq.saturating_add(1);
        start.push(line(at, message, seq, ""));
    }
    let reply = ANSWER.repeat(3);
    let letters: Vec<char> = reply.chars().collect();
    let mut frames = Vec::new();
    rt.update(move |win: &mut Win, _| {
        let _ = feed(win, &start.join("\n"));
    });
    for chunk in letters.chunks(14) {
        seq = seq.saturating_add(1);
        let delta = line(19, message, seq, &chunk.iter().collect::<String>());
        rt.update(move |win: &mut Win, _| {
            if let Ok(mut hub) = win.hub.try_borrow_mut() {
                let _ = play_line(&mut hub.model, &delta);
            }
        });
        frames.push(timed(rt, FRAME));
    }
    report(name, frames)
}

fn scroll(name: &str, rt: &mut Runtime<Win>) -> f64 {
    let (x, y) = (WINDOW.0 * 0.5, WINDOW.1 * 0.5);
    let mut frames = Vec::new();
    for step in 0..240 {
        let dy = if step < 160 { 40.0 } else { -40.0 };
        rt.wheel_xy(x, y, 0.0, dy);
        frames.push(timed(rt, FRAME));
    }
    report(name, frames)
}

fn hover(name: &str, rt: &mut Runtime<Win>) {
    let mut frames = Vec::new();
    for step in 0..120 {
        let x = 300.0 + (step as f32) * 4.0;
        rt.pointer_move(x, 300.0 + ((step % 7) as f32) * 30.0);
        frames.push(timed(rt, FRAME));
    }
    report(name, frames);
}

fn focus_composer(rt: &mut Runtime<Win>) -> Check {
    let all = rt.elements();
    let input = all
        .iter()
        .find_map(|e| e.key.clone().filter(|k| k.ends_with(".composer.input")))
        .ok_or("no composer is drawn")?;
    rt.update(move |_, tx| tx.focus(input.clone(), true));
    rt.frame(FRAME);
    Ok(())
}

fn letter(letter: char) -> KeyEvent {
    KeyEvent {
        key: Key::Text(letter.to_string()),
        mods: Mods::default(),
    }
}

fn typing(name: &str, rt: &mut Runtime<Win>) -> Result<f64, Box<dyn Error>> {
    focus_composer(rt)?;
    let mut frames = Vec::new();
    for typed in "a budget is a number in one table and a feel is a frame".chars() {
        rt.key(letter(typed));
        frames.push(timed(rt, FRAME));
    }
    Ok(report(name, frames))
}

#[test]
fn a_typed_key_and_a_command_are_timed_to_the_frame_that_shows_them() -> Check {
    let (lines, _, _) = answers(1, 0);
    let mut rt = window(&lines)?;
    focus_composer(&mut rt)?;
    support::spans::on();
    rt.key(letter('k'));
    rt.update(|win: &mut Win, _| dispatch(win, Msg::Command(Route::Model, Run::new(FLIP_CHAT))));
    let _ = support::spans::take();
    let traced = yd_core::spans::frame();
    rt.frame(FRAME);
    drop(traced);
    let events = support::spans::take();
    let spans = |name| support::spans::durations(&events, name).len();
    assert_eq!(spans(KEY_TO_SCREEN), 1, "{events:?}");
    assert_eq!(spans(CLICK_TO_OPEN), 1, "{events:?}");
    Ok(())
}

fn flip(name: &str, rt: &mut Runtime<Win>) {
    let mut frames = Vec::new();
    for _ in 0..6 {
        rt.update(|win: &mut Win, _| {
            dispatch(win, Msg::Command(Route::Model, Run::new(FLIP_CHAT)))
        });
        for _ in 0..120 {
            let (ms, more) = frame(rt, FRAME);
            frames.push(ms);
            if !more {
                break;
            }
        }
    }
    report(name, frames);
}

#[test]
fn streaming_into_a_new_thread() -> Check {
    let (lines, seq, message) = answers(1, 0);
    let mut rt = window(&lines)?;
    stream_into("stream_new_thread", &mut rt, seq, message);
    Ok(())
}

#[test]
fn a_long_thread_of_answers() -> Check {
    let (lines, seq, message) = answers(40, 60);
    let mut rt = window(&lines)?;
    // Incident: lines numbered out of order are dropped by the reducer, and this thread once
    // drew nothing while its numbers read as fast.
    let answers = drawn(&rt, ".answer");
    assert!(
        answers >= 60,
        "the open turn's answers are drawn, and the earlier turns' near it: {answers}"
    );
    scroll("scroll_answers", &mut rt);
    typing("type_answers", &mut rt)?;
    flip("flip_answers", &mut rt);
    hover("hover_answers", &mut rt);
    stream_into("stream_answers", &mut rt, seq, message);
    Ok(())
}

#[test]
fn a_turn_of_many_tool_calls() -> Check {
    let (lines, seq) = tool_lines(20);
    let mut rt = window(&lines)?;
    let rows = drawn(&rt, ".step.");
    assert!(rows > 50, "the turn draws {rows} tool rows");
    scroll("scroll_tools", &mut rt);
    typing("type_tools", &mut rt)?;
    flip("flip_tools", &mut rt);
    hover("hover_tools", &mut rt);
    stream_into("stream_tools", &mut rt, seq, 9_000);
    Ok(())
}

#[test]
fn a_turn_of_many_tool_calls_with_life_sized_outputs() -> Check {
    let (lines, seq) = heavy_tool_lines(25, 30_000);
    let mut rt = window(&lines)?;
    let rows = drawn(&rt, ".step.");
    assert!(rows > 50, "the turn draws {rows} tool rows");
    let scrolled = scroll("scroll_heavy", &mut rt);
    let typed = typing("type_heavy", &mut rt)?;
    flip("flip_heavy", &mut rt);
    hover("hover_heavy", &mut rt);
    let streamed = stream_into("stream_heavy", &mut rt, seq, 9_000);
    // What `tests/budgets/run.py` judges: the 95th percentile frame of each.
    println!("\nbudget scroll_long_turn_ms {scrolled:.3}");
    println!("\nbudget type_long_turn_ms {typed:.3}");
    println!("\nbudget stream_long_turn_ms {streamed:.3}");
    Ok(())
}

/// A long night's work in one turn: what a frame costs must not follow how much was done.
#[test]
fn a_turn_of_a_thousand_tool_calls() -> Check {
    let (lines, seq) = tool_lines(400);
    let mut rt = window(&lines)?;
    scroll("scroll_thousand", &mut rt);
    typing("type_thousand", &mut rt)?;
    flip("flip_thousand", &mut rt);
    hover("hover_thousand", &mut rt);
    stream_into("stream_thousand", &mut rt, seq, 9_000);
    Ok(())
}

/// The same conversations on a phone's glass, where every turn is drawn open.
#[test]
fn a_phone_scrolls_back_through_a_long_thread() -> Check {
    for (what, (lines, seq, message)) in [
        ("answers", answers(60, 40)),
        ("tools", {
            let (lines, seq) = tool_lines(100);
            (lines, seq, 9_000)
        }),
    ] {
        let win = fresh()?;
        feed(&win, &lines)?;
        {
            let mut hub = win.hub.try_borrow_mut()?;
            root::blank(&mut hub, root::MAIN);
            hub.model.tokens = yd_ui::theme::scale::phone(hub.model.tokens.clone(), 1.0);
            hub.model.wire.served = Some(PaneKind::WIRED.to_vec());
            hub.stage = yd_ui::pane::Stage::View(yd_panes::compact::view);
            yd_ui::grid_view::view::narrow::set(&mut hub, root::MAIN, true);
        }
        let mut rt = Runtime::new(win, root::view, PHONE, Env::new(true, 1.0));
        rt.poll = Some(root::poll);
        rt.on_key = Some(root::on_key);
        for _ in 0..30 {
            rt.frame(FRAME);
        }
        let mut frames = Vec::new();
        for _ in 0..600 {
            // A hard flick: a phone's height every seven frames.
            rt.wheel_xy(PHONE.0 * 0.5, PHONE.1 * 0.5, 0.0, 120.0);
            frames.push(timed(&mut rt, FRAME));
        }
        report(&format!("phone_scroll_{what}"), frames);
        rt.wheel_xy(PHONE.0 * 0.5, PHONE.1 * 0.5, 0.0, -1_000_000.0);
        rt.frame(FRAME);
        typing(&format!("phone_type_{what}"), &mut rt)?;
        stream_into(&format!("phone_stream_{what}"), &mut rt, seq, message);
    }
    Ok(())
}

/// Incident: a provider's burst was drawn whole in one frame, twenty words and two lines at a
/// time. Holds the most words one frame adds and the most points it moves what is being read.
#[test]
fn a_burst_of_words_is_paced_out_and_moves_the_page_smoothly() -> Check {
    let (lines, mut seq, message) = answers(3, 2);
    let mut rt = window(&lines)?;
    let message = message.saturating_add(1);
    let mut send = |rt: &mut Runtime<Win>, at: usize, words: &str| {
        seq = seq.saturating_add(1);
        let line = line(at, message, seq, words);
        rt.update(move |win: &mut Win, _| {
            let _ = feed(win, &line);
        });
    };
    send(&mut rt, 17, "");
    send(&mut rt, 18, "");
    let reply = ANSWER.repeat(2);
    let letters: Vec<char> = reply.chars().collect();
    let mut bursts = letters.chunks(120);
    let shown = |rt: &Runtime<Win>| {
        let all = rt.elements();
        let answers = |e: &&rune::ElementInfo| {
            let key = e.key.as_deref().unwrap_or_default();
            key.ends_with(".answer") && !e.exiting
        };
        let of = |e: &rune::ElementInfo| (e.label.clone().unwrap_or_default().len(), e.rect[1]);
        all.iter().rfind(answers).map(of).unwrap_or_default()
    };
    let (mut words, mut moves, mut still) = (0, 0.0_f32, 0);
    let mut was = shown(&rt);
    for frame in 0..960 {
        if frame % 48 == 0
            && let Some(burst) = bursts.next()
        {
            send(&mut rt, 19, &burst.iter().collect::<String>());
        }
        rt.frame(FRAME);
        let now = shown(&rt);
        if frame > 96 {
            words = words.max(now.0.saturating_sub(was.0));
            moves = moves.max((now.1 - was.1).abs());
            still += usize::from(now == was);
        }
        was = now;
    }
    println!("\nfeel burst most_bytes={words} most_points={moves:.1} still={still}/863");
    assert!(
        words <= 40,
        "one frame drew {words} bytes of a burst at once"
    );
    assert!(moves <= 6.0, "one frame moved the page {moves} points");
    Ok(())
}

/// Opens a pane by its command and closes it again six times, every frame until each rests or
/// a second passes; `part` is in the open pane's keys.
fn open_and_close(name: &str, rt: &mut Runtime<Win>, command: CommandId, part: &str) -> Check {
    let mut frames = Vec::new();
    for _ in 0..6 {
        for step in [command, CLOSE] {
            rt.update(move |win: &mut Win, tx| {
                yd_ui::grid_view::view::run(win, tx, step);
            });
            for _ in 0..120 {
                let (ms, more) = frame(rt, FRAME);
                frames.push(ms);
                if !more {
                    break;
                }
            }
            let open = drawn(rt, part) > 0;
            assert_eq!(open, step == command, "{part} is drawn only while open");
        }
    }
    report(name, frames);
    Ok(())
}

#[test]
fn a_sidebar_of_three_hundred_threads() -> Check {
    let (lines, _, _) = answers(40, 60);
    let mut rt = window(&lines)?;
    rt.update(|win: &mut Win, _| many_threads(win, 306));
    rt.frame(FRAME);
    let rows = drawn(&rt, ".sidebar-row");
    assert!(rows > 20, "the sidebar draws {rows} thread rows");
    let mut frames = Vec::new();
    for step in 0..240 {
        let dy = if step < 160 { -40.0 } else { 40.0 };
        rt.wheel_xy(90.0, WINDOW.1 * 0.5, 0.0, dy);
        frames.push(timed(&mut rt, FRAME));
    }
    report("scroll_sidebar", frames);
    typing("type_sidebar", &mut rt)?;
    let files = yd_ui::grid_view::picker::show(PaneKind::Files).ok_or("no Show Files")?;
    open_and_close("open_pane_sidebar", &mut rt, files, "files-")
}

/// How many drawn elements have `part` in their key.
fn drawn(rt: &Runtime<Win>, part: &str) -> usize {
    let all = rt.elements();
    let keyed = all.iter().filter_map(|e| e.key.as_deref());
    keyed.filter(|key| key.contains(part)).count()
}

/// The drawn and the laid-out height of the streaming answer.
fn answer_heights(rt: &Runtime<Win>) -> Result<(f32, f32), Box<dyn Error>> {
    let all = rt.elements();
    let answer = all
        .iter()
        .rfind(|e| e.key.as_deref().is_some_and(|k| k.ends_with(".answer")))
        .ok_or("no answer is drawn")?;
    Ok((answer.rect[3], answer.target[3]))
}

#[test]
fn a_streaming_answer_glides_to_its_height_and_lands_on_it() -> Check {
    let (lines, mut seq, message) = answers(1, 0);
    let mut rt = window(&lines)?;
    let message = message.saturating_add(1);
    let mut arriving = Vec::new();
    for (at, words) in [(17, ""), (18, ""), (19, ANSWER)] {
        seq = seq.saturating_add(1);
        arriving.push(line(at, message, seq, words));
    }
    rt.update(move |win: &mut Win, _| {
        let _ = feed(win, &arriving.join("\n"));
    });
    rt.frame(FRAME);
    let (drawn, whole) = answer_heights(&rt)?;
    assert!(whole > 200.0, "the answer lays out {whole} tall");
    assert!(
        drawn < whole - 20.0,
        "a whole answer arriving at once is drawn {drawn} of {whole} on its first frame: it snapped"
    );
    // A row still streaming holds its last line back; whole, it lands on its height.
    let mut ending = Vec::new();
    for at in [21, 22] {
        seq = seq.saturating_add(1);
        ending.push(line(at, message, seq, ANSWER));
    }
    rt.update(move |win: &mut Win, _| {
        let _ = feed(win, &ending.join("\n"));
    });
    for _ in 0..240 {
        rt.frame(FRAME);
    }
    let (drawn, whole) = answer_heights(&rt)?;
    assert!(
        (drawn - whole).abs() < 0.5,
        "two seconds after it ended the answer is drawn {drawn} of {whole}"
    );
    Ok(())
}
